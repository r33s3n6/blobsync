use axum::body::Body;
use axum::extract::{Multipart, Path, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use chrono::Utc;
use domain::{Blob, BlobId, Node, NodeId, NodeType, SortOrder};

use crate::blob_store::variants;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::AppState;

/// 从文件名提取扩展名（不含点号，小写）
fn ext_from_name(name: &str) -> String {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
}

fn ext_from_mime(mime: &str) -> &str {
    match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        _ => "",
    }
}

/// 确保缩略图已生成并存储，返回 key。key 由 content_hash 推导，无需写 DB。
async fn ensure_thumbnail(
    blob_store: &crate::blob_store::BlobStore,
    content_hash: &str,
    mime: &str,
) -> Option<String> {
    let h = content_hash;
    let thumb_key = format!("_thumb/{}/{}/{}.webp", &h[..2], &h[2..4], h);
    let storage_key = format!("{}/{}/{}", &h[..2], &h[2..4], h);

    if blob_store.root().join(&thumb_key).exists() {
        return Some(thumb_key);
    }

    if mime.starts_with("image/") {
        let data = blob_store.read(&storage_key).await.ok()?;
        let thumb_data: Vec<u8> =
            tokio::task::spawn_blocking(move || variants::generate_thumbnail(&data))
                .await
                .ok()?
                .ok()??;
        blob_store
            .store_with_key(&thumb_key, &thumb_data)
            .await
            .ok()?;
        Some(thumb_key)
    } else if mime.starts_with("video/") {
        let video_path = blob_store.root().join(&storage_key);
        let thumb_data = variants::generate_video_thumbnail(&video_path)
            .await
            .ok()??;
        blob_store
            .store_with_key(&thumb_key, &thumb_data)
            .await
            .ok()?;
        Some(thumb_key)
    } else {
        None
    }
}

/// 确保 resampled 版本已生成并存储，返回 key。
async fn ensure_resampled(
    blob_store: &crate::blob_store::BlobStore,
    content_hash: &str,
    mime: &str,
) -> Option<String> {
    if !mime.starts_with("image/") {
        return None;
    }
    let h = content_hash;
    let resampled_key = format!("_resampled/{}/{}/{}.webp", &h[..2], &h[2..4], h);
    let storage_key = format!("{}/{}/{}", &h[..2], &h[2..4], h);

    if blob_store.root().join(&resampled_key).exists() {
        return Some(resampled_key);
    }

    let data = blob_store.read(&storage_key).await.ok()?;
    let resampled_data = tokio::task::spawn_blocking(move || variants::generate_resampled(&data))
        .await
        .ok()?
        .ok()??;
    blob_store
        .store_with_key(&resampled_key, &resampled_data)
        .await
        .ok()?;
    Some(resampled_key)
}

/// 上传文件：接收 multipart，创建 blob + file 节点
/// 上传成功后立即后台预生成缩略图和 resampled 变体
pub async fn upload(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> AppResult<Json<Vec<Node>>> {
    let mut parent_id: Option<NodeId> = None;
    let mut created_nodes = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("multipart error: {e}")))?
    {
        let field_name = field.name().unwrap_or("").to_string();

        if field_name == "parent_id" {
            let text = field
                .text()
                .await
                .map_err(|e| AppError::BadRequest(format!("read parent_id: {e}")))?;
            if !text.is_empty() {
                parent_id = Some(
                    text.parse()
                        .map_err(|_| AppError::BadRequest("invalid parent_id".into()))?,
                );
            }
            continue;
        }

        if field_name != "file" {
            continue;
        }

        let file_name = field.file_name().unwrap_or("unnamed").to_string();
        let ext = ext_from_name(&file_name);
        let mime = field
            .content_type()
            .unwrap_or("application/octet-stream")
            .to_string();
        let data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("read file data: {e}")))?;

        let size = data.len() as i64;
        let (content_hash, _storage_key) = state.blob_store.store(&data).await?;

        let (blob_id, is_new_blob, new_hash, new_mime) =
            match db::blobs::find_by_hash(&state.db, &content_hash).await? {
                Some(existing) => (existing.id, false, String::new(), String::new()),
                None => {
                    let blob = Blob {
                        id: BlobId::new(),
                        content_hash: content_hash.clone(),
                        size_bytes: size,
                        mime: mime.clone(),
                        ext,
                        created_at: Utc::now(),
                    };
                    db::blobs::insert(&state.db, &blob).await?;
                    let id = blob.id;
                    (id, true, content_hash, mime.clone())
                }
            };

        // 后台预生成变体，不阻塞上传响应
        if is_new_blob && (new_mime.starts_with("image/") || new_mime.starts_with("video/")) {
            let bs = state.blob_store.clone();
            tokio::spawn(async move {
                let _ = ensure_thumbnail(&bs, &new_hash, &new_mime).await;
                let _ = ensure_resampled(&bs, &new_hash, &new_mime).await;
            });
        }

        let now = Utc::now();
        let node = Node {
            id: NodeId::new(),
            parent_id,
            name: file_name,
            node_type: NodeType::File,
            blob_id: Some(blob_id),
            sort_order: SortOrder::default(),
            remark: None,
            tags: vec![],
            rating: None,
            version: 1,
            deleted: false,
            created_at: now,
            updated_at: now,
        };

        db::nodes::insert(&state.db, &node).await?;
        created_nodes.push(node);
    }

    Ok(Json(created_nodes))
}

/// 客户端同步上传：使用客户端指定的 blob_id。
/// 若该 blob 已存在则幂等返回 OK。上传后后台预生成变体。
pub async fn put_blob_with_id(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> AppResult<Json<()>> {
    // 幂等：已存在则直接返回
    if db::blobs::find_by_id(&state.db, id).await?.is_some() {
        return Ok(Json(()));
    }

    let mime = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    let (content_hash, _storage_key) = state.blob_store.store(&body).await?;
    let ext = ext_from_mime(&mime).to_string();

    let blob = Blob {
        id,
        content_hash: content_hash.clone(),
        size_bytes: body.len() as i64,
        mime: mime.clone(),
        ext,
        created_at: Utc::now(),
    };
    db::blobs::insert(&state.db, &blob).await?;

    // 后台预生成变体
    if mime.starts_with("image/") || mime.starts_with("video/") {
        let bs = state.blob_store.clone();
        let mime_c = mime.clone();
        tokio::spawn(async move {
            let _ = ensure_thumbnail(&bs, &content_hash, &mime_c).await;
            let _ = ensure_resampled(&bs, &content_hash, &mime_c).await;
        });
    }

    Ok(Json(()))
}

/// 下载 blob 原始内容
pub async fn download(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    let data = state.blob_store.read(&blob.storage_key()).await?;

    Ok((
        [
            (header::CONTENT_TYPE, blob.mime),
            (header::CONTENT_LENGTH, data.len().to_string()),
        ],
        Body::from(data),
    ))
}

/// 缩略图：优先读缓存，不存在则按需生成并写回
pub async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    let key = blob.thumbnail_key();
    // key 总是可推导，直接尝试读取；不存在则生成
    if let Ok(data) = state.blob_store.read(&key).await {
        return Ok((
            [(header::CONTENT_TYPE, "image/webp".to_string())],
            Body::from(data),
        ));
    }

    if ensure_thumbnail(&state.blob_store, &blob.content_hash, &blob.mime)
        .await
        .is_some()
    {
        let data = state
            .blob_store
            .read(&key)
            .await
            .map_err(|_| AppError::NotFound)?;
        return Ok((
            [(header::CONTENT_TYPE, "image/webp".to_string())],
            Body::from(data),
        ));
    }

    Err(AppError::NotFound)
}

/// Resampled 版本：优先读缓存，不存在则按需生成并写回（图片）
pub async fn resampled(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    let key = blob.resampled_key();
    if let Ok(data) = state.blob_store.read(&key).await {
        return Ok((
            [(header::CONTENT_TYPE, "image/webp".to_string())],
            Body::from(data),
        ));
    }

    if blob.mime.starts_with("image/") {
        if ensure_resampled(&state.blob_store, &blob.content_hash, &blob.mime)
            .await
            .is_some()
        {
            let data = state
                .blob_store
                .read(&key)
                .await
                .map_err(|_| AppError::NotFound)?;
            return Ok((
                [(header::CONTENT_TYPE, "image/webp".to_string())],
                Body::from(data),
            ));
        }
    }

    // 原图不够大（无 resampled），直接返回原图
    let data = state.blob_store.read(&blob.storage_key()).await?;
    Ok(([(header::CONTENT_TYPE, blob.mime)], Body::from(data)))
}
