use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::IntoResponse;
use domain::BlobId;

use crate::AppState;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::tree::BlobInfo;

/// 共享 HTTP 客户端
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

/// 下载原始 blob（从本地缓存）
pub async fn download(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    let cache_info = db::blobs::get_cache_info(&state.db, id)
        .await?
        .ok_or_else(|| AppError::BadRequest("文件未缓存在本地".into()))?;

    if !cache_info.has_original {
        return Err(AppError::BadRequest("原始文件未缓存".into()));
    }

    let data = state.cache.read_blob_by_hash(&blob.content_hash).await?;

    Ok((
        [
            (header::CONTENT_TYPE, blob.mime),
            (header::CONTENT_LENGTH, data.len().to_string()),
        ],
        Body::from(data),
    ))
}

/// 获取缩略图：本地缓存优先，未命中则从服务端拉取并缓存
pub async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    // 1. 本地缩略图缓存命中（校验文件确实存在）
    if state.cache.has_thumbnail(&blob.content_hash) {
        if let Ok(data) = state.cache.read_thumbnail_by_hash(&blob.content_hash).await {
            return Ok((
                [(header::CONTENT_TYPE, "image/webp".to_string())],
                Body::from(data),
            ));
        }
        // 文件不存在则重置状态，继续往下尝试
        db::blobs::mark_has_thumbnail(&state.db, id).await.ok(); // 不报错，下面重新生成
    }

    // 2. 有原始文件在本地 → 就地生成缩略图，不需要服务端
    if state.cache.has_blob(&blob.content_hash) {
        if blob.mime.starts_with("image/") {
            if let Ok(orig_data) = state.cache.read_blob_by_hash(&blob.content_hash).await {
                if let Ok(Some(_)) = state
                    .cache
                    .store_thumbnail(&orig_data, &blob.content_hash)
                    .await
                {
                    db::blobs::mark_has_thumbnail(&state.db, id).await?;
                    refresh_blob_info_in_tree(&state, &blob).await;
                    if let Ok(data) = state.cache.read_thumbnail_by_hash(&blob.content_hash).await {
                        return Ok((
                            [(header::CONTENT_TYPE, "image/webp".to_string())],
                            Body::from(data),
                        ));
                    }
                }
            }
        } else if blob.mime.starts_with("video/") {
            let video_path = state.cache.root().join("blobs").join(
                crate::cache::BlobCache::original_path_for_hash(&blob.content_hash),
            );
            if let Ok(Some(_)) = state
                .cache
                .store_video_thumbnail(&video_path, &blob.content_hash)
                .await
            {
                db::blobs::mark_has_thumbnail(&state.db, id).await?;
                refresh_blob_info_in_tree(&state, &blob).await;
                if let Ok(data) = state.cache.read_thumbnail_by_hash(&blob.content_hash).await {
                    return Ok((
                        [(header::CONTENT_TYPE, "image/webp".to_string())],
                        Body::from(data),
                    ));
                }
            }
        }
    }

    // 3. 本地无原始文件 → 从服务端拉取并缓存
    let server_url = state
        .server_url
        .as_deref()
        .ok_or_else(|| AppError::NotFound)?;

    let url = format!(
        "{}/api/blobs/{}/thumbnail",
        server_url.trim_end_matches('/'),
        id
    );
    let resp = http_client()
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;

    if !resp.status().is_success() {
        return Err(AppError::NotFound);
    }

    let data = resp
        .bytes()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;

    state
        .cache
        .store_thumbnail_data(&data, &blob.content_hash)
        .await?;
    db::blobs::mark_has_thumbnail(&state.db, id).await?;
    refresh_blob_info_in_tree(&state, &blob).await;

    Ok((
        [(header::CONTENT_TYPE, "image/webp".to_string())],
        Body::from(data),
    ))
}

/// 获取 resampled 版本：本地缓存优先，未命中则从服务端拉取并缓存
/// 仅支持图片；非图片返回 404
pub async fn resampled(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    if !blob.mime.starts_with("image/") {
        // 非图片不存在 resampled 版本，直接返回 404
        return Err(AppError::NotFound);
    }

    // 本地 resampled 缓存命中
    if state.cache.has_resampled(&blob.content_hash) {
        if let Ok(data) = state.cache.read_resampled_by_hash(&blob.content_hash).await {
            return Ok((
                [(header::CONTENT_TYPE, "image/webp".to_string())],
                Body::from(data),
            ));
        }
    }

    // 缓存未命中：从服务端拉取
    let server_url = state
        .server_url
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("未配置服务端地址".into()))?;

    let url = format!(
        "{}/api/blobs/{}/resampled",
        server_url.trim_end_matches('/'),
        id
    );
    let resp = http_client()
        .get(&url)
        .send()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;

    if !resp.status().is_success() {
        return Err(AppError::NotFound);
    }

    let data = resp
        .bytes()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;

    state
        .cache
        .store_resampled_data(&data, &blob.content_hash)
        .await?;
    db::blobs::mark_has_resampled(&state.db, id).await?;
    refresh_blob_info_in_tree(&state, &blob).await;

    Ok((
        [(header::CONTENT_TYPE, "image/webp".to_string())],
        Body::from(data),
    ))
}

/// 从 DB 重新读取 blob 缓存状态并更新内存树 blob info
async fn refresh_blob_info_in_tree(state: &AppState, blob: &domain::Blob) {
    let info = match db::blobs::get_cache_info(&state.db, blob.id).await {
        Ok(Some(c)) => BlobInfo {
            mime: blob.mime.clone(),
            has_original: c.has_original,
            has_resampled: c.has_resampled,
            has_thumbnail: c.has_thumbnail,
        },
        _ => return,
    };
    state.tree.update_blob_info(blob.id, info);
}
