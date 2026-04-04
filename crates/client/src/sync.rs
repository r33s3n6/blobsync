use domain::{BlobFact, Node, PushRequest, PushResponse, PushResultStatus};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::HashSet;

use crate::cache::BlobCache;
use crate::conflict;
use crate::db;
use crate::pending;
use crate::tree::NodeTree;
use crate::ws::{Broadcaster, WsEvent};

// ---- 数据类型 ----

#[derive(Debug, Deserialize)]
pub struct BootstrapResponse {
    pub nodes: Vec<Node>,
    pub blobs: Vec<BlobFact>,
    pub latest_seq: i64,
}

#[derive(Debug, Deserialize)]
pub struct ChangeItem {
    pub seq: i64,
    pub node_id: String,
    pub change_type: i32,
    pub version: i64,
    pub node: Option<Node>,
}

#[derive(Debug, Deserialize)]
pub struct ChangesResponse {
    pub changes: Vec<ChangeItem>,
    pub latest_seq: i64,
    pub global_latest_seq: i64,
    pub has_more: bool,
    #[serde(default)]
    pub blobs: Vec<BlobFact>,
}

#[derive(Debug, Serialize)]
pub struct SyncSummary {
    pub synced_nodes: i64,
    pub synced_blobs: i64,
    pub pending_ops: i64,
    pub server_connected: bool,
    pub thumbnails_downloaded: i64,
    pub remote_pending: i64,
    pub pin_downloads_pending: i64,
    pub pin_downloading: bool,
}

fn http_client() -> reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .pool_max_idle_per_host(4)
                .timeout(std::time::Duration::from_secs(60))
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .expect("创建 HTTP 客户端失败")
        })
        .clone()
}

// ---- Bootstrap ----

pub async fn bootstrap(
    pool: &SqlitePool,
    _cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
    broadcaster: &Broadcaster,
) -> anyhow::Result<SyncSummary> {
    tracing::info!("开始 bootstrap，正在从服务端拉取全量快照");
    let url = format!("{}/api/bootstrap/tree", server_url.trim_end_matches('/'));
    let client = http_client();
    let resp: BootstrapResponse = client.get(&url).send().await?.json().await?;
    tracing::info!(
        nodes = resp.nodes.len(),
        blobs = resp.blobs.len(),
        latest_seq = resp.latest_seq,
        "bootstrap 快照拉取完成"
    );

    let mut node_count = 0i64;
    let mut blob_count = 0i64;
    let server_node_ids: HashSet<_> = resp.nodes.iter().map(|node| node.id).collect();

    for blob in &resp.blobs {
        db::blobs::upsert_from_server(pool, blob).await?;
        blob_count += 1;
    }

    for node in &resp.nodes {
        db::nodes::upsert_from_server(pool, node).await?;
        node_count += 1;
    }

    db::nodes::prune_missing_synced_active(pool, &server_node_ids).await?;

    set_sync_state(pool, "sync_seq", &resp.latest_seq.to_string()).await?;
    set_sync_state(pool, "bootstrap_done", "true").await?;
    set_sync_state(pool, "force_bootstrap", "false").await?;

    reload_tree(pool, tree).await;
    pending::prune_resolved(pool).await?;
    broadcaster.send(WsEvent::SyncCompleted);

    let pending = db::ops::pending_count(pool).await?;

    Ok(SyncSummary {
        synced_nodes: node_count,
        synced_blobs: blob_count,
        pending_ops: pending,
        server_connected: true,
        thumbnails_downloaded: 0,
        remote_pending: 0,
        pin_downloads_pending: 0,
        pin_downloading: false,
    })
}

// ---- 增量同步 ----

pub async fn incremental_pull(
    pool: &SqlitePool,
    cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
    broadcaster: &Broadcaster,
) -> anyhow::Result<SyncSummary> {
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');

    let current_seq = get_sync_state(pool, "sync_seq")
        .await?
        .unwrap_or("0".into())
        .parse::<i64>()
        .unwrap_or(0);

    let bootstrapped = get_sync_state(pool, "bootstrap_done").await?;
    if bootstrapped.as_deref() != Some("true") {
        return bootstrap(pool, cache, tree, server_url, broadcaster).await;
    }

    let force_bootstrap = get_sync_state(pool, "force_bootstrap").await?;
    if force_bootstrap.as_deref() == Some("true") {
        return bootstrap(pool, cache, tree, server_url, broadcaster).await;
    }

    tracing::info!(since = current_seq, "开始增量同步");
    let mut total_nodes = 0i64;
    let mut since = current_seq;

    loop {
        let url = format!("{base_url}/api/sync/changes?since={since}&limit=500");
        let resp: ChangesResponse = client.get(&url).send().await?.json().await?;
        tracing::debug!(
            changes = resp.changes.len(),
            blobs = resp.blobs.len(),
            latest_seq = resp.latest_seq,
            has_more = resp.has_more,
            "拉取增量变更"
        );

        for change in &resp.changes {
            if let Some(ref node) = change.node {
                db::nodes::upsert_from_server(pool, node).await?;
                total_nodes += 1;
            }
        }

        for blob in &resp.blobs {
            db::blobs::upsert_from_server(pool, blob).await?;
        }

        since = resp.latest_seq;
        set_sync_state(pool, "sync_seq", &since.to_string()).await?;

        if !resp.has_more {
            break;
        }
    }

    reload_tree(pool, tree).await;
    pending::prune_resolved(pool).await?;
    broadcaster.send(WsEvent::SyncCompleted);

    let pending = db::ops::pending_count(pool).await?;
    tracing::info!(
        synced_nodes = total_nodes,
        seq = since,
        pending_ops = pending,
        "增量同步完成"
    );
    Ok(SyncSummary {
        synced_nodes: total_nodes,
        synced_blobs: 0,
        pending_ops: pending,
        server_connected: true,
        thumbnails_downloaded: 0,
        remote_pending: 0,
        pin_downloads_pending: 0,
        pin_downloading: false,
    })
}

// ---- Push blobs ----

pub async fn push_blobs(
    pool: &SqlitePool,
    cache: &BlobCache,
    server_url: &str,
) -> anyhow::Result<i64> {
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');

    let pending = db::blobs::list_needs_upload(pool).await?;
    let mut count = 0i64;

    for (blob_id, mime, hash) in pending {
        let data = match cache.read_blob_by_hash(&hash).await {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("读取本地 blob 失败 {}: {e}", blob_id.0);
                continue;
            }
        };

        let url = format!("{base_url}/api/blobs/{}", blob_id.0);
        let resp = client
            .put(&url)
            .header("Content-Type", &mime)
            .body(data)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().is_success() => {
                db::blobs::clear_needs_upload(pool, blob_id).await?;
                count += 1;
            }
            Ok(r) => tracing::warn!("上传 blob {} 失败: {}", blob_id.0, r.status()),
            Err(e) => tracing::warn!("上传 blob {} 网络错误: {e}", blob_id.0),
        }
    }

    Ok(count)
}

// ---- Push changes ----

pub async fn push_changes(pool: &SqlitePool, server_url: &str) -> anyhow::Result<i64> {
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');

    let pending = db::ops::list_pending(pool).await?;
    if pending.is_empty() {
        return Ok(0);
    }

    let ops = pending
        .iter()
        .map(pending::to_push_operation)
        .collect::<anyhow::Result<Vec<_>>>()?;

    let url = format!("{base_url}/api/sync/push");
    let resp: PushResponse = client
        .post(&url)
        .json(&PushRequest { ops })
        .send()
        .await?
        .json()
        .await?;

    let mut success_count = 0i64;
    let op_entity_map: std::collections::HashMap<&str, &str> = pending
        .iter()
        .map(|op| (op.op_id.as_str(), op.entity_id.as_str()))
        .collect();
    let op_map: std::collections::HashMap<&str, &db::ops::PendingOp> = pending
        .iter()
        .map(|op| (op.op_id.as_str(), op))
        .collect();
    let mut force_bootstrap = false;

    for result in &resp.results {
        match result.status {
            PushResultStatus::Applied => {
                db::ops::mark_done(pool, &result.op_id).await?;
                if let Some(&entity_id) = op_entity_map.get(result.op_id.as_str()) {
                    if let Ok(node_id) = entity_id.parse::<domain::NodeId>() {
                        db::nodes::set_sync_status(pool, node_id).await?;
                    }
                }
                success_count += 1;
            }
            PushResultStatus::Conflict => {
                tracing::warn!(
                    "push op {} 发生冲突，采用服务端结果: {:?}",
                    result.op_id,
                    result.conflict_version
                );
                if let Some(op) = op_map.get(result.op_id.as_str()) {
                    let resolution = conflict::preserve_local_change(pool, op, result).await?;
                    force_bootstrap |= resolution.force_bootstrap;
                }
                db::ops::mark_done(pool, &result.op_id).await?;
                success_count += 1;
            }
            PushResultStatus::Rejected => {
                let mut cleared = false;
                if let Some(op) = op_map.get(result.op_id.as_str()) {
                    let resolution = conflict::preserve_local_change(pool, op, result).await?;
                    force_bootstrap |= resolution.force_bootstrap;
                    if resolution.clear_pending {
                        db::ops::mark_done(pool, &result.op_id).await?;
                        cleared = true;
                    }
                }

                if !cleared {
                    tracing::warn!(
                        "push op {} 被服务端拒绝: code={:?} error={:?}",
                        result.op_id,
                        result.error_code,
                        result.error
                    );
                }
            }
        }
    }

    if force_bootstrap {
        set_sync_state(pool, "force_bootstrap", "true").await?;
    }

    db::ops::cleanup_done(pool).await?;
    Ok(success_count)
}

// ---- Full sync ----

pub async fn full_sync(
    pool: &SqlitePool,
    cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
    broadcaster: &Broadcaster,
) -> anyhow::Result<SyncSummary> {
    let blobs_uploaded = push_blobs(pool, cache, server_url).await.unwrap_or(0);
    if blobs_uploaded > 0 {
        tracing::info!("uploaded {blobs_uploaded} local blobs to server");
    }

    let pushed = push_changes(pool, server_url).await.unwrap_or(0);
    tracing::info!("pushed {pushed} operations");

    let summary = incremental_pull(pool, cache, tree, server_url, broadcaster).await?;

    Ok(summary)
}

// ---- 按需下载 ----

pub async fn download_resampled(
    cache: &BlobCache,
    server_url: &str,
    blob: &BlobFact,
) -> anyhow::Result<()> {
    if !blob.mime.starts_with("image/") {
        return Ok(());
    }
    if cache.has_resampled(&blob.content_hash).await {
        return Ok(());
    }
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');
    let url = format!("{base_url}/api/blobs/{}/resampled", blob.id);
    tracing::debug!(blob_id = %blob.id, mime = %blob.mime, "开始下载 resampled");
    let resp = client.get(&url).send().await?;
    let status = resp.status();
    if !status.is_success() {
        tracing::warn!(
            blob_id = %blob.id,
            mime = %blob.mime,
            hash = %blob.content_hash,
            status = %status,
            "下载 resampled 失败，服务端返回非成功状态"
        );
        return Err(anyhow::anyhow!(
            "resampled 下载失败 blob={} status={}",
            blob.id,
            status
        ));
    }
    let data = resp.bytes().await?;
    cache
        .store_resampled_data(&data, &blob.content_hash)
        .await?;
    tracing::debug!(blob_id = %blob.id, bytes = data.len(), "resampled 下载完成");
    Ok(())
}

pub async fn download_original(
    cache: &BlobCache,
    server_url: &str,
    blob: &BlobFact,
) -> anyhow::Result<()> {
    if cache.has_blob(&blob.content_hash).await {
        return Ok(());
    }
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');
    let url = format!("{base_url}/api/blobs/{}", blob.id);
    tracing::debug!(blob_id = %blob.id, mime = %blob.mime, "开始下载原始 blob");
    let resp = client.get(&url).send().await?;
    let status = resp.status();
    if !status.is_success() {
        tracing::warn!(
            blob_id = %blob.id,
            mime = %blob.mime,
            hash = %blob.content_hash,
            status = %status,
            "下载原始 blob 失败，服务端返回非成功状态"
        );
        return Err(anyhow::anyhow!(
            "原始 blob 下载失败 blob={} status={}",
            blob.id,
            status
        ));
    }
    let data = resp.bytes().await?;
    cache
        .store_blob_downloaded(&data, &blob.content_hash)
        .await?;
    tracing::info!(blob_id = %blob.id, bytes = data.len(), "原始 blob 下载完成");
    Ok(())
}

// ---- 状态查询 ----

pub async fn status(pool: &SqlitePool, server_url: Option<&str>) -> anyhow::Result<SyncSummary> {
    let pending = db::ops::pending_count(pool).await?;

    let mut connected = false;
    let mut remote_pending = 0i64;

    if let Some(url) = server_url {
        let client = http_client();
        let base_url = url.trim_end_matches('/');

        if client
            .get(format!("{base_url}/api/nodes/roots"))
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await
            .is_ok()
        {
            connected = true;

            let current_seq = get_sync_state(pool, "sync_seq")
                .await?
                .unwrap_or("0".into())
                .parse::<i64>()
                .unwrap_or(0);
            let bootstrapped = get_sync_state(pool, "bootstrap_done").await?;

            if bootstrapped.as_deref() != Some("true") {
                remote_pending = -1;
            } else {
                let changes_url =
                    format!("{base_url}/api/sync/changes?since={current_seq}&limit=0");
                if let Ok(resp) = client
                    .get(&changes_url)
                    .timeout(std::time::Duration::from_secs(3))
                    .send()
                    .await
                {
                    if let Ok(changes) = resp.json::<ChangesResponse>().await {
                        remote_pending = changes.global_latest_seq - current_seq;
                    }
                }
            }
        }
    }

    let (node_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM nodes WHERE sync_status = 0 AND deleted = 0")
            .fetch_one(pool)
            .await?;
    let (blob_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM blobs")
        .fetch_one(pool)
        .await?;

    Ok(SyncSummary {
        synced_nodes: node_count,
        synced_blobs: blob_count,
        pending_ops: pending,
        server_connected: connected,
        thumbnails_downloaded: 0,
        remote_pending,
        pin_downloads_pending: 0,
        pin_downloading: false,
    })
}

// ---- 辅助 ----

async fn set_sync_state(pool: &SqlitePool, key: &str, value: &str) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO sync_state (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

async fn get_sync_state(pool: &SqlitePool, key: &str) -> anyhow::Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM sync_state WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(v,)| v))
}

/// 从 DB 重新加载内存树
async fn reload_tree(pool: &SqlitePool, tree: &NodeTree) {
    let nodes = db::nodes::list_all(pool).await.unwrap_or_default();
    let blob_infos = db::blobs::list_all_for_tree(pool).await.unwrap_or_default();
    tree.load(nodes, blob_infos).await;
}
