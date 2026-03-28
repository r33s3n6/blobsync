use domain::Blob;
use domain::Node;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::cache::BlobCache;
use crate::db;
use crate::tree::NodeTree;

// ---- 数据类型 ----

/// Bootstrap 响应
#[derive(Debug, Deserialize)]
pub struct BootstrapResponse {
    pub nodes: Vec<Node>,
    pub blobs: Vec<Blob>,
    pub latest_seq: i64,
}

/// 增量变更条目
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
    /// 此批次涉及的 blob 元数据（服务端新上传的文件）
    #[serde(default)]
    pub blobs: Vec<Blob>,
}

/// Push 操作
#[derive(Debug, Serialize)]
pub struct PushOp {
    pub op_id: String,
    pub entity_id: String,
    pub op_type: i32,
    pub payload: serde_json::Value,
    pub base_version: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PushRequest {
    pub ops: Vec<PushOp>,
}

#[derive(Debug, Deserialize)]
pub struct PushResultItem {
    pub op_id: String,
    pub ok: bool,
    pub conflict_version: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PushResponse {
    pub results: Vec<PushResultItem>,
}

/// 同步摘要
#[derive(Debug, Serialize)]
pub struct SyncSummary {
    pub synced_nodes: i64,
    pub synced_blobs: i64,
    pub pending_ops: i64,
    pub server_connected: bool,
    pub thumbnails_downloaded: i64,
    /// 服务端有更新的变更数（用于提示用户还有内容未同步）
    pub remote_pending: i64,
    /// pin 要求未满足的文件数（正在下载或等待下载）
    pub pin_downloads_pending: i64,
    /// 是否正在执行 pin 下载
    pub pin_downloading: bool,
}

/// 共享 HTTP 客户端（连接复用）
fn http_client() -> reqwest::Client {
    // 使用全局单例避免每次创建新连接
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

// ---- 全量同步（bootstrap） ----

pub async fn bootstrap(
    pool: &SqlitePool,
    _cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
) -> anyhow::Result<SyncSummary> {
    let url = format!("{}/api/bootstrap/tree", server_url.trim_end_matches('/'));
    let client = http_client();
    let resp: BootstrapResponse = client.get(&url).send().await?.json().await?;

    let mut node_count = 0i64;
    let mut blob_count = 0i64;

    // 写入 blob 元数据
    for blob in &resp.blobs {
        db::blobs::upsert_from_server(pool, blob).await?;
        blob_count += 1;
    }

    // 写入节点
    for node in &resp.nodes {
        db::nodes::upsert_from_server(pool, node).await?;
        node_count += 1;
    }

    // 保存同步游标
    set_sync_state(pool, "sync_seq", &resp.latest_seq.to_string()).await?;
    set_sync_state(pool, "bootstrap_done", "true").await?;

    // 缩略图按需加载：WebUI 请求时从服务端拉取并缓存，不再全量下载

    // 刷新内存树
    reload_tree(pool, tree).await;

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
) -> anyhow::Result<SyncSummary> {
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');

    // 读取当前同步游标
    let current_seq = get_sync_state(pool, "sync_seq")
        .await?
        .unwrap_or("0".into())
        .parse::<i64>()
        .unwrap_or(0);

    // 如果从未 bootstrap，先做全量
    let bootstrapped = get_sync_state(pool, "bootstrap_done").await?;
    if bootstrapped.as_deref() != Some("true") {
        return bootstrap(pool, cache, tree, server_url).await;
    }

    let mut total_nodes = 0i64;
    let mut since = current_seq;

    loop {
        let url = format!("{base_url}/api/sync/changes?since={since}&limit=500");
        let resp: ChangesResponse = client.get(&url).send().await?.json().await?;

        for change in &resp.changes {
            if let Some(ref node) = change.node {
                db::nodes::upsert_from_server(pool, node).await?;
                total_nodes += 1;
            }
        }

        // 保存此批次携带的 blob 元数据（增量同步中新上传的文件）
        for blob in &resp.blobs {
            db::blobs::upsert_from_server(pool, blob).await?;
        }

        since = resp.latest_seq;
        set_sync_state(pool, "sync_seq", &since.to_string()).await?;

        if !resp.has_more {
            break;
        }
    }

    // 刷新内存树
    reload_tree(pool, tree).await;

    let pending = db::ops::pending_count(pool).await?;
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

// ---- 上传本地 blob 到服务端（在 push_changes 之前调用）----

/// 将所有 needs_upload=1 的本地 blob 推送到服务端。
/// 使用 PUT /api/blobs/{id} 接口，幂等安全。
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

// ---- Push 本地变更到服务端 ----

pub async fn push_changes(
    pool: &SqlitePool,
    server_url: &str,
) -> anyhow::Result<i64> {
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');

    let pending = db::ops::list_pending(pool).await?;
    if pending.is_empty() {
        return Ok(0);
    }

    let ops: Vec<PushOp> = pending
        .iter()
        .map(|op| PushOp {
            op_id: op.op_id.clone(),
            entity_id: op.entity_id.clone(),
            op_type: op.op_type,
            payload: serde_json::from_str(&op.payload).unwrap_or(serde_json::Value::Object(Default::default())),
            base_version: op.base_version,
        })
        .collect();

    let url = format!("{base_url}/api/sync/push");
    let resp: PushResponse = client
        .post(&url)
        .json(&PushRequest { ops })
        .send()
        .await?
        .json()
        .await?;

    let mut success_count = 0i64;
    // 建立 op_id → entity_id 映射，用于回写 sync_status
    let op_entity_map: std::collections::HashMap<&str, &str> = pending
        .iter()
        .map(|op| (op.op_id.as_str(), op.entity_id.as_str()))
        .collect();

    for result in &resp.results {
        if result.ok {
            db::ops::mark_done(pool, &result.op_id).await?;
            // push 成功后回写本地 sync_status
            if let Some(&entity_id) = op_entity_map.get(result.op_id.as_str()) {
                if let Ok(node_id) = entity_id.parse::<domain::NodeId>() {
                    db::nodes::set_sync_status(pool, node_id).await?;
                }
            }
            success_count += 1;
        } else {
            tracing::warn!(
                "push op {} failed: {:?}",
                result.op_id,
                result.error
            );
            // 冲突时丢弃本地变更，重置 sync_status 以便下次 pull 覆盖
            db::ops::mark_done(pool, &result.op_id).await?;
            if let Some(&entity_id) = op_entity_map.get(result.op_id.as_str()) {
                if let Ok(node_id) = entity_id.parse::<domain::NodeId>() {
                    db::nodes::set_sync_status(pool, node_id).await?;
                }
            }
        }
    }

    db::ops::cleanup_done(pool).await?;
    Ok(success_count)
}

// ---- 双向同步（完整流程） ----

pub async fn full_sync(
    pool: &SqlitePool,
    cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
) -> anyhow::Result<SyncSummary> {
    // 1. 先上传本地 blob，确保服务端有数据，再推送节点 ops 不会出现 "node not found"
    let blobs_uploaded = push_blobs(pool, cache, server_url).await.unwrap_or(0);
    if blobs_uploaded > 0 {
        tracing::info!("uploaded {blobs_uploaded} local blobs to server");
    }

    // 2. 推送本地节点变更（create/update/delete/move）
    let pushed = push_changes(pool, server_url).await.unwrap_or(0);
    tracing::info!("pushed {pushed} operations");

    // 3. 拉取服务端变更
    let summary = incremental_pull(pool, cache, tree, server_url).await?;

    Ok(summary)
}

// ---- 按需下载 ----

/// 按需下载指定 blob 的 resampled 版本
/// 仅支持图片（mime 以 image/ 开头），非图片直接返回 false
pub async fn download_resampled(
    pool: &SqlitePool,
    cache: &BlobCache,
    server_url: &str,
    blob: &Blob,
) -> anyhow::Result<bool> {
    if !blob.mime.starts_with("image/") {
        // 非图片类型无 resampled，不视为失败
        return Ok(false);
    }
    if cache.has_resampled(&blob.content_hash) {
        db::blobs::mark_has_resampled(pool, blob.id).await?;
        return Ok(true);
    }
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');
    let url = format!("{base_url}/api/blobs/{}/resampled", blob.id);
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Ok(false);
    }
    let data = resp.bytes().await?;
    cache.store_resampled_data(&data, &blob.content_hash).await?;
    db::blobs::mark_has_resampled(pool, blob.id).await?;
    Ok(true)
}

/// 按需下载指定 blob 的原始内容（带 hash 校验）
pub async fn download_original(
    pool: &SqlitePool,
    cache: &BlobCache,
    server_url: &str,
    blob: &Blob,
) -> anyhow::Result<bool> {
    if cache.has_blob(&blob.content_hash) {
        db::blobs::mark_has_original(pool, blob.id).await?;
        return Ok(true);
    }
    let client = http_client();
    let base_url = server_url.trim_end_matches('/');
    let url = format!("{base_url}/api/blobs/{}", blob.id);
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Ok(false);
    }
    let data = resp.bytes().await?;
    // 校验 hash，防止网络损坏或服务端返回错误文件
    cache.store_blob_downloaded(&data, &blob.content_hash).await?;
    db::blobs::mark_has_original(pool, blob.id).await?;
    Ok(true)
}

// ---- 状态查询 ----

pub async fn status(pool: &SqlitePool, server_url: Option<&str>) -> anyhow::Result<SyncSummary> {
    let pending = db::ops::pending_count(pool).await?;

    let mut connected = false;
    let mut remote_pending = 0i64;

    if let Some(url) = server_url {
        let client = http_client();
        let base_url = url.trim_end_matches('/');

        // 检查服务器连接
        if client
            .get(format!("{base_url}/api/nodes/roots"))
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .await
            .is_ok()
        {
            connected = true;

            // 检查是否有未拉取的远端变更
            let current_seq = get_sync_state(pool, "sync_seq")
                .await?
                .unwrap_or("0".into())
                .parse::<i64>()
                .unwrap_or(0);
            let bootstrapped = get_sync_state(pool, "bootstrap_done").await?;

            if bootstrapped.as_deref() != Some("true") {
                // 从未 bootstrap，标记为有远端内容待同步
                remote_pending = -1; // 特殊值，表示需要初始同步
            } else {
                // 通过增量接口获取全局最新 seq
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
    let row: Option<(String,)> =
        sqlx::query_as("SELECT value FROM sync_state WHERE key = ?")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(v,)| v))
}

/// 从 DB 重新加载内存树（同步完成后调用）
async fn reload_tree(pool: &SqlitePool, tree: &NodeTree) {
    let nodes = db::nodes::list_all(pool).await.unwrap_or_default();
    let blob_rows = db::blobs::list_all_with_cache(pool).await.unwrap_or_default();
    let blob_infos: Vec<(domain::BlobId, crate::tree::BlobInfo)> = blob_rows
        .into_iter()
        .map(|(blob, cache)| {
            let info = crate::tree::BlobInfo {
                mime: blob.mime,
                has_original: cache.has_original,
                has_resampled: cache.has_resampled,
                has_thumbnail: cache.has_thumbnail,
            };
            (blob.id, info)
        })
        .collect();
    tree.load(nodes, blob_infos);
}
