use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use domain::{Blob, BlobId, CacheTier, mime_supports_resampled, mime_supports_thumbnail};

// 内容寻址的资源永久不变，缓存一年
const CACHE_MAX_AGE: &str = "public, max-age=31536000, immutable";

use crate::AppState;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::ws::{BlobCacheTier, WsEvent};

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

// ---- 服务端请求：类型化包装，避免散落 format! ----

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
        .map(|b| b.to_vec())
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

// ---- 响应构建 ----

fn ok_with_mime(data: Vec<u8>, mime: &str) -> AppResult<Response> {
    Ok((
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::CONTENT_LENGTH, data.len().to_string()),
            (header::CACHE_CONTROL, CACHE_MAX_AGE.to_string()),
        ],
        Body::from(data),
    )
        .into_response())
}

fn ok_webp(data: Vec<u8>) -> AppResult<Response> {
    ok_with_mime(data, "image/webp")
}

fn notify_blob_cached(state: &AppState, blob_id: BlobId, tier: BlobCacheTier) {
    state.broadcaster.send(WsEvent::BlobCached {
        blob_id: blob_id.to_string(),
        tier,
    });
}

// ---- 辅助：确定按需拉取的目标层级 ----

/// 根据 pin 要求和 MIME 类型，决定从服务端拉取的目标层级
fn resolve_fetch_tier(state: &AppState, blob_id: BlobId, mime: &str) -> CacheTier {
    let node_ids = state.tree.find_nodes_by_blob(blob_id);
    let max_pin = node_ids
        .iter()
        .map(|&nid| state.tree.effective_pin_level(nid))
        .max()
        .unwrap_or(CacheTier::None);

    if max_pin != CacheTier::None {
        return max_pin;
    }

    // 无 pin 要求：图片按需拉 resampled，其余拉原图
    if mime_supports_resampled(mime) {
        CacheTier::Resampled
    } else {
        CacheTier::Full
    }
}

/// 从服务端拉取并同步保存到本地，返回数据和实际 MIME
async fn fetch_and_store(
    state: &AppState,
    id: BlobId,
    blob: &Blob,
    target: CacheTier,
) -> AppResult<(Vec<u8>, String)> {
    match target {
        CacheTier::Full => {
            let data = fetch_blob_from_server(state, id).await?;
            state
                .cache
                .store_blob_downloaded(&data, &blob.content_hash)
                .await
                .map_err(|e| AppError::Internal(e.into()))?;
            notify_blob_cached(state, id, BlobCacheTier::Full);
            Ok((data, blob.mime.clone()))
        }
        _ => {
            // 仅图片支持 resampled；非图片回退到原图
            if mime_supports_resampled(&blob.mime) {
                let data = fetch_resampled_from_server(state, id).await?;
                state
                    .cache
                    .store_resampled_data(&data, &blob.content_hash)
                    .await
                    .map_err(|e| AppError::Internal(e.into()))?;
                notify_blob_cached(state, id, BlobCacheTier::Resampled);
                Ok((data, "image/webp".to_string()))
            } else {
                let data = fetch_blob_from_server(state, id).await?;
                state
                    .cache
                    .store_blob_downloaded(&data, &blob.content_hash)
                    .await
                    .map_err(|e| AppError::Internal(e.into()))?;
                notify_blob_cached(state, id, BlobCacheTier::Full);
                Ok((data, blob.mime.clone()))
            }
        }
    }
}

// ---- 辅助：本地生成缩略图（图片/视频统一入口） ----

async fn try_generate_thumbnail_locally(state: &AppState, blob: &Blob) -> Option<Vec<u8>> {
    let hash = &blob.content_hash;

    // 优先使用原始文件（质量最高）
    if state.cache.has_blob(hash) {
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

    // 有 resampled 可退而求其次
    if blob.mime.starts_with("image/") && state.cache.has_resampled(hash) {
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

// ---- API handlers ----

/// 返回本地最高画质内容；无本地缓存时按 pin 要求从服务端按需拉取
pub async fn download(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<Response> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    // 本地有原图 → 直接返回
    if state.cache.has_blob(&blob.content_hash) {
        let data = state.cache.read_blob_by_hash(&blob.content_hash).await?;
        return ok_with_mime(data, &blob.mime);
    }

    // 本地有 resampled → 返回（作为原图不可用时的高画质回退）
    if state.cache.has_resampled(&blob.content_hash) {
        if let Ok(data) = state.cache.read_resampled_by_hash(&blob.content_hash).await {
            return ok_webp(data);
        }
    }

    // 本地无内容，按 pin/MIME 决定从服务端拉取的层级，同步落盘
    let target = resolve_fetch_tier(&state, id, &blob.mime);
    let (data, mime) = fetch_and_store(&state, id, &blob, target).await?;
    ok_with_mime(data, &mime)
}

/// 缩略图：本地缓存 → 本地生成 → 服务端拉取
pub async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<Response> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    // 本地已有缩略图
    if state.cache.has_thumbnail(&blob.content_hash) {
        if let Ok(data) = state.cache.read_thumbnail_by_hash(&blob.content_hash).await {
            return ok_webp(data);
        }
    }

    // 尝试从本地素材生成
    if let Some(data) = try_generate_thumbnail_locally(&state, &blob).await {
        notify_blob_cached(&state, id, BlobCacheTier::Thumbnail);
        return ok_webp(data);
    }

    // MIME 不支持缩略图 → 404
    if !mime_supports_thumbnail(&blob.mime) {
        return Err(AppError::NotFound);
    }

    // 从服务端拉取
    let data = fetch_thumbnail_from_server(&state, id).await?;
    state
        .cache
        .store_thumbnail_data(&data, &blob.content_hash)
        .await?;
    notify_blob_cached(&state, id, BlobCacheTier::Thumbnail);
    ok_webp(data)
}

/// resampled 版本：仅图片
pub async fn resampled(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<Response> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    if !mime_supports_resampled(&blob.mime) {
        return Err(AppError::NotFound);
    }

    // 本地已有
    if state.cache.has_resampled(&blob.content_hash) {
        if let Ok(data) = state.cache.read_resampled_by_hash(&blob.content_hash).await {
            return ok_webp(data);
        }
    }

    // 本地有原始文件 → 就地生成
    if state.cache.has_blob(&blob.content_hash) {
        if let Ok(orig) = state.cache.read_blob_by_hash(&blob.content_hash).await {
            if let Ok(Some(_)) = state.cache.store_resampled(&orig, &blob.content_hash).await {
                notify_blob_cached(&state, id, BlobCacheTier::Resampled);
                if let Ok(data) = state.cache.read_resampled_by_hash(&blob.content_hash).await {
                    return ok_webp(data);
                }
            }
        }
    }

    // 从服务端拉取
    let data = fetch_resampled_from_server(&state, id).await?;
    state
        .cache
        .store_resampled_data(&data, &blob.content_hash)
        .await?;
    notify_blob_cached(&state, id, BlobCacheTier::Resampled);
    ok_webp(data)
}
