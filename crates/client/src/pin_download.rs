use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use domain::{BlobId, CacheTier, NodeId};
use sqlx::SqlitePool;

use crate::cache::BlobCache;
use crate::db;
use crate::sync;
use crate::tree::NodeTree;

/// Pin 下载进度状态（跨线程共享）
#[derive(Clone)]
pub struct PinDownloadState {
    /// 当前待下载的文件数量
    pub pending: Arc<AtomicI64>,
    /// 是否正在运行下载任务
    pub active: Arc<AtomicBool>,
}

impl PinDownloadState {
    pub fn new() -> Self {
        Self {
            pending: Arc::new(AtomicI64::new(0)),
            active: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn pending_count(&self) -> i64 {
        self.pending.load(Ordering::Relaxed)
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }
}

/// 启动后台 pin 下载循环。
/// 周期性扫描内存树中 pin 不满足的文件，逐个下载。
/// 网络失败时自动退避重试。
pub fn spawn_pin_download_loop(
    pool: SqlitePool,
    cache: BlobCache,
    tree: NodeTree,
    server_url: Option<String>,
    state: PinDownloadState,
) {
    tokio::spawn(async move {
        // 启动延迟，等待初始化完成
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut backoff = Duration::from_secs(5);
        let max_backoff = Duration::from_secs(120);

        loop {
            let Some(ref url) = server_url else {
                // 未配置服务端，不执行下载
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            };

            let unsatisfied = tree.list_pin_unsatisfied();
            state
                .pending
                .store(unsatisfied.len() as i64, Ordering::Relaxed);

            if unsatisfied.is_empty() {
                state.active.store(false, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }

            state.active.store(true, Ordering::Relaxed);
            let mut had_error = false;

            for (node_id, blob_id, target_tier, current_tier) in &unsatisfied {
                match download_to_tier(
                    &pool,
                    &cache,
                    &tree,
                    url,
                    *node_id,
                    *blob_id,
                    *target_tier,
                    *current_tier,
                )
                .await
                {
                    Ok(()) => {
                        // 成功，更新 pending 计数
                        state.pending.fetch_sub(1, Ordering::Relaxed);
                        backoff = Duration::from_secs(5);
                    }
                    Err(e) => {
                        tracing::warn!("pin 下载失败 node={}, blob={}: {e}", node_id, blob_id);
                        had_error = true;
                        break; // 网络错误时中断当前批次，等待重试
                    }
                }
            }

            if had_error {
                state.active.store(false, Ordering::Relaxed);
                tracing::info!("pin 下载遇到错误，{:.0}s 后重试", backoff.as_secs_f64());
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(max_backoff);
            } else {
                // 全部完成，短暂等待后再次扫描
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    });
}

/// 触发一次立即扫描下载（设置 pin 后调用）
pub async fn trigger_pin_download(
    pool: &SqlitePool,
    cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
    state: &PinDownloadState,
) {
    let unsatisfied = tree.list_pin_unsatisfied();
    state
        .pending
        .store(unsatisfied.len() as i64, Ordering::Relaxed);

    if unsatisfied.is_empty() {
        return;
    }

    state.active.store(true, Ordering::Relaxed);

    for (node_id, blob_id, target_tier, current_tier) in &unsatisfied {
        match download_to_tier(
            pool,
            cache,
            tree,
            server_url,
            *node_id,
            *blob_id,
            *target_tier,
            *current_tier,
        )
        .await
        {
            Ok(()) => {
                state.pending.fetch_sub(1, Ordering::Relaxed);
            }
            Err(e) => {
                tracing::warn!("pin 下载失败 node={}, blob={}: {e}", node_id, blob_id);
                break;
            }
        }
    }

    state.active.store(false, Ordering::Relaxed);
}

/// 将指定 blob 下载到目标层级
async fn download_to_tier(
    pool: &SqlitePool,
    cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
    _node_id: NodeId,
    blob_id: BlobId,
    target: CacheTier,
    current: CacheTier,
) -> anyhow::Result<()> {
    let blob = db::blobs::find_by_id(pool, blob_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("blob 元数据缺失: {}", blob_id))?;

    // 按目标层级下载；resampled 仅对图片有效
    match target {
        CacheTier::Resampled if current < CacheTier::Resampled => {
            if blob.mime.starts_with("image/") {
                sync::download_resampled(pool, cache, server_url, &blob).await?;
            } else {
                // 非图片无法 resample，降级为原始文件
                sync::download_original(pool, cache, server_url, &blob).await?;
            }
            // 更新内存树 blob info
            if let Ok(Some(info)) = db::blobs::get_cache_info(pool, blob_id).await {
                let blob_info = crate::tree::BlobInfo {
                    mime: blob.mime.clone(),
                    has_original: info.has_original,
                    has_resampled: info.has_resampled,
                    has_thumbnail: info.has_thumbnail,
                };
                tree.update_blob_info(blob_id, blob_info);
            }
        }
        CacheTier::Full => {
            // Full 需要先下载 resampled（仅图片），再下载 original
            if current < CacheTier::Resampled && blob.mime.starts_with("image/") {
                let _ = sync::download_resampled(pool, cache, server_url, &blob).await;
            }
            sync::download_original(pool, cache, server_url, &blob).await?;
            // 更新内存树 blob info
            if let Ok(Some(info)) = db::blobs::get_cache_info(pool, blob_id).await {
                let blob_info = crate::tree::BlobInfo {
                    mime: blob.mime.clone(),
                    has_original: info.has_original,
                    has_resampled: info.has_resampled,
                    has_thumbnail: info.has_thumbnail,
                };
                tree.update_blob_info(blob_id, blob_info);
            }
        }
        _ => {}
    }

    Ok(())
}
