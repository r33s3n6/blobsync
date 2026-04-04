use domain::{BlobFact, BlobId, CacheTier, mime_supports_resampled, mime_supports_thumbnail};

use crate::AppState;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::ws::{BlobCacheTier, WsEvent};

#[derive(Debug, Clone)]
pub struct BinaryPayload {
    pub data: Vec<u8>,
    pub mime: String,
}

fn http_client() -> reqwest::Client {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .pool_max_idle_per_host(4)
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("创建 HTTP 客户端失败")
        })
        .clone()
}

pub async fn download(state: &AppState, id: BlobId) -> AppResult<BinaryPayload> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    if state.cache.has_blob(&blob.content_hash).await {
        let data = state.cache.read_blob_by_hash(&blob.content_hash).await?;
        return Ok(BinaryPayload {
            data,
            mime: blob.mime.clone(),
        });
    }

    if state.cache.has_resampled(&blob.content_hash).await {
        if let Ok(data) = state.cache.read_resampled_by_hash(&blob.content_hash).await {
            return Ok(BinaryPayload {
                data,
                mime: "image/webp".to_string(),
            });
        }
    }

    let target = resolve_fetch_tier(state, id, &blob.mime).await;
    fetch_and_store(state, id, &blob, target).await
}

pub async fn thumbnail(state: &AppState, id: BlobId) -> AppResult<BinaryPayload> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    if state.cache.has_thumbnail(&blob.content_hash).await {
        if let Ok(data) = state.cache.read_thumbnail_by_hash(&blob.content_hash).await {
            return Ok(BinaryPayload {
                data,
                mime: "image/webp".to_string(),
            });
        }
    }

    if let Some(data) = try_generate_thumbnail_locally(state, &blob).await {
        notify_blob_cached(state, id, BlobCacheTier::Thumbnail);
        return Ok(BinaryPayload {
            data,
            mime: "image/webp".to_string(),
        });
    }

    if !mime_supports_thumbnail(&blob.mime) {
        return Err(AppError::NotFound);
    }

    let data = fetch_thumbnail_from_server(state, id).await?;
    state
        .cache
        .store_thumbnail_data(&data, &blob.content_hash)
        .await?;
    notify_blob_cached(state, id, BlobCacheTier::Thumbnail);
    Ok(BinaryPayload {
        data,
        mime: "image/webp".to_string(),
    })
}

pub async fn resampled(state: &AppState, id: BlobId) -> AppResult<BinaryPayload> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    if !mime_supports_resampled(&blob.mime) {
        return Err(AppError::NotFound);
    }

    if state.cache.has_resampled(&blob.content_hash).await {
        if let Ok(data) = state.cache.read_resampled_by_hash(&blob.content_hash).await {
            return Ok(BinaryPayload {
                data,
                mime: "image/webp".to_string(),
            });
        }
    }

    if state.cache.has_blob(&blob.content_hash).await {
        if let Ok(orig) = state.cache.read_blob_by_hash(&blob.content_hash).await {
            if let Ok(Some(_)) = state.cache.store_resampled(&orig, &blob.content_hash).await {
                notify_blob_cached(state, id, BlobCacheTier::Resampled);
                if let Ok(data) = state.cache.read_resampled_by_hash(&blob.content_hash).await {
                    return Ok(BinaryPayload {
                        data,
                        mime: "image/webp".to_string(),
                    });
                }
            }
        }
    }

    let data = fetch_resampled_from_server(state, id).await?;
    state
        .cache
        .store_resampled_data(&data, &blob.content_hash)
        .await?;
    notify_blob_cached(state, id, BlobCacheTier::Resampled);
    Ok(BinaryPayload {
        data,
        mime: "image/webp".to_string(),
    })
}

async fn fetch_from_server(state: &AppState, path: &str) -> AppResult<Vec<u8>> {
    let server_url = state.server_url.as_deref().ok_or(AppError::NotFound)?;
    let url = format!("{}{}", server_url.trim_end_matches('/'), path);
    let resp = http_client()
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    if !resp.status().is_success() {
        return Err(AppError::NotFound);
    }
    resp.bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|e| AppError::Internal(e.into()))
}

async fn fetch_blob_from_server(state: &AppState, id: BlobId) -> AppResult<Vec<u8>> {
    fetch_from_server(state, &format!("/api/blobs/{id}")).await
}

async fn fetch_thumbnail_from_server(state: &AppState, id: BlobId) -> AppResult<Vec<u8>> {
    fetch_from_server(state, &format!("/api/blobs/{id}/thumbnail")).await
}

async fn fetch_resampled_from_server(state: &AppState, id: BlobId) -> AppResult<Vec<u8>> {
    fetch_from_server(state, &format!("/api/blobs/{id}/resampled")).await
}

fn notify_blob_cached(state: &AppState, blob_id: BlobId, tier: BlobCacheTier) {
    state.broadcaster.send(WsEvent::BlobCached {
        blob_id: blob_id.to_string(),
        tier,
    });
}

async fn resolve_fetch_tier(state: &AppState, blob_id: BlobId, mime: &str) -> CacheTier {
    let max_pin = state.tree.max_effective_pin_by_blob(blob_id).await;
    if max_pin != CacheTier::None {
        return max_pin;
    }

    if mime_supports_resampled(mime) {
        CacheTier::Resampled
    } else {
        CacheTier::Full
    }
}

async fn fetch_and_store(
    state: &AppState,
    id: BlobId,
    blob: &BlobFact,
    target: CacheTier,
) -> AppResult<BinaryPayload> {
    match target {
        CacheTier::Full => {
            let data = fetch_blob_from_server(state, id).await?;
            state
                .cache
                .store_blob_downloaded(&data, &blob.content_hash)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
            notify_blob_cached(state, id, BlobCacheTier::Full);
            Ok(BinaryPayload {
                data,
                mime: blob.mime.clone(),
            })
        }
        _ => {
            if mime_supports_resampled(&blob.mime) {
                let data = fetch_resampled_from_server(state, id).await?;
                state
                    .cache
                    .store_resampled_data(&data, &blob.content_hash)
                    .await
                    .map_err(|e| AppError::Internal(e.into()))?;
                notify_blob_cached(state, id, BlobCacheTier::Resampled);
                Ok(BinaryPayload {
                    data,
                    mime: "image/webp".to_string(),
                })
            } else {
                let data = fetch_blob_from_server(state, id).await?;
                state
                    .cache
                    .store_blob_downloaded(&data, &blob.content_hash)
                    .await
                    .map_err(|e| AppError::Internal(e.into()))?;
                notify_blob_cached(state, id, BlobCacheTier::Full);
                Ok(BinaryPayload {
                    data,
                    mime: blob.mime.clone(),
                })
            }
        }
    }
}

async fn try_generate_thumbnail_locally(state: &AppState, blob: &BlobFact) -> Option<Vec<u8>> {
    let hash = &blob.content_hash;

    if state.cache.has_blob(hash).await {
        if blob.mime.starts_with("image/") {
            if let Ok(orig) = state.cache.read_blob_by_hash(hash).await {
                if let Ok(Some(_)) = state.cache.store_thumbnail(&orig, hash).await {
                    if let Ok(data) = state.cache.read_thumbnail_by_hash(hash).await {
                        return Some(data);
                    }
                }
            }
        } else if blob.mime.starts_with("video/") {
            let path = state.cache.blob_path(hash);
            if let Ok(Some(_)) = state.cache.store_video_thumbnail(&path, hash).await {
                if let Ok(data) = state.cache.read_thumbnail_by_hash(hash).await {
                    return Some(data);
                }
            }
        }
    }

    if blob.mime.starts_with("image/") && state.cache.has_resampled(hash).await {
        if let Ok(resampled) = state.cache.read_resampled_by_hash(hash).await {
            if let Ok(Some(_)) = state.cache.store_thumbnail(&resampled, hash).await {
                if let Ok(data) = state.cache.read_thumbnail_by_hash(hash).await {
                    return Some(data);
                }
            }
        }
    }

    None
}