use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use domain::{BlobId, CacheTier, NodeId};
use sqlx::SqlitePool;

use crate::cache::BlobCache;
use crate::db;
use crate::sync;
use crate::tree::NodeTree;
use crate::ws::{BlobCacheTier, Broadcaster, WsEvent};

#[derive(Clone)]
pub struct PinDownloadState {
    pub pending: Arc<AtomicI64>,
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

pub fn spawn_pin_download_loop(
    pool: SqlitePool,
    cache: BlobCache,
    tree: NodeTree,
    server_url: Option<String>,
    state: PinDownloadState,
    broadcaster: Broadcaster,
) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut backoff = Duration::from_secs(5);
        let max_backoff = Duration::from_secs(120);

        loop {
            let Some(ref url) = server_url else {
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            };

            let unsatisfied = tree.list_pin_unsatisfied(&cache);
            state
                .pending
                .store(unsatisfied.len() as i64, Ordering::Relaxed);

            if unsatisfied.is_empty() {
                state.active.store(false, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }

            state.active.store(true, Ordering::Relaxed);
            broadcaster.send(WsEvent::PinProgress {
                pending: unsatisfied.len() as i64,
                active: true,
            });
            let mut had_error = false;

            for (node_id, blob_id, target_tier, current_tier) in &unsatisfied {
                match download_to_tier(
                    &pool,
                    &cache,
                    &tree,
                    url,
                    &broadcaster,
                    *node_id,
                    *blob_id,
                    *target_tier,
                    *current_tier,
                )
                .await
                {
                    Ok(()) => {
                        state.pending.fetch_sub(1, Ordering::Relaxed);
                        backoff = Duration::from_secs(5);
                    }
                    Err(e) => {
                        tracing::warn!("pin 下载失败 node={}, blob={}: {e}", node_id, blob_id);
                        had_error = true;
                        break;
                    }
                }
            }

            if had_error {
                state.active.store(false, Ordering::Relaxed);
                broadcaster.send(WsEvent::PinProgress {
                    pending: state.pending_count(),
                    active: false,
                });
                tracing::info!("pin 下载遇到错误，{:.0}s 后重试", backoff.as_secs_f64());
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(max_backoff);
            } else {
                broadcaster.send(WsEvent::PinProgress {
                    pending: 0,
                    active: false,
                });
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    });
}

pub async fn trigger_pin_download(
    pool: &SqlitePool,
    cache: &BlobCache,
    tree: &NodeTree,
    server_url: &str,
    state: &PinDownloadState,
    broadcaster: &Broadcaster,
) {
    let unsatisfied = tree.list_pin_unsatisfied(cache);
    state
        .pending
        .store(unsatisfied.len() as i64, Ordering::Relaxed);

    if unsatisfied.is_empty() {
        return;
    }

    state.active.store(true, Ordering::Relaxed);
    broadcaster.send(WsEvent::PinProgress {
        pending: unsatisfied.len() as i64,
        active: true,
    });

    for (node_id, blob_id, target_tier, current_tier) in &unsatisfied {
        match download_to_tier(
            pool,
            cache,
            tree,
            server_url,
            broadcaster,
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
    broadcaster.send(WsEvent::PinProgress {
        pending: state.pending_count(),
        active: false,
    });
}

async fn download_to_tier(
    pool: &SqlitePool,
    cache: &BlobCache,
    _tree: &NodeTree,
    server_url: &str,
    broadcaster: &Broadcaster,
    _node_id: NodeId,
    blob_id: BlobId,
    target: CacheTier,
    current: CacheTier,
) -> anyhow::Result<()> {
    let blob = db::blobs::find_by_id(pool, blob_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("blob 元数据缺失: {}", blob_id))?;

    tracing::info!(
        blob_id = %blob_id,
        mime = %blob.mime,
        resampled_status = ?blob.resampled_status,
        target = ?target,
        current = ?current,
        "开始 pin 下载"
    );

    match target {
        CacheTier::Resampled if current < CacheTier::Resampled => {
            if blob.mime.starts_with("image/") {
                sync::download_resampled(cache, server_url, &blob).await?;
            } else {
                sync::download_original(cache, server_url, &blob).await?;
            }
        }
        CacheTier::Full => {
            if current < CacheTier::Resampled && blob.mime.starts_with("image/") {
                // 先尝试 resampled，失败不阻断 original 下载
                if let Err(e) = sync::download_resampled(cache, server_url, &blob).await {
                    tracing::warn!(blob_id = %blob_id, "resampled 下载失败（继续下载原图）: {e}");
                }
            }
            sync::download_original(cache, server_url, &blob).await?;
        }
        _ => {}
    }

    let tier = cache.content_tier(&blob.content_hash);
    let cache_tier = match tier {
        CacheTier::None => BlobCacheTier::Thumbnail, // 不应该到这里，但安全回退
        CacheTier::Resampled => BlobCacheTier::Resampled,
        CacheTier::Full => BlobCacheTier::Full,
    };
    tracing::info!(blob_id = %blob_id, achieved_tier = ?tier, "pin 下载完成");
    broadcaster.send(WsEvent::BlobCached {
        blob_id: blob_id.to_string(),
        tier: cache_tier,
    });

    Ok(())
}
