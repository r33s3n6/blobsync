use axum::body::Body;
use axum::extract::{Multipart, Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use domain::{BlobFact, BlobId, Node, NodeId, NodeType, ServerBlob, SortOrder, VariantStatus};

use crate::db;
use crate::error::{AppError, AppResult};
use crate::variants::{ensure_variant, spawn_background_variants, VariantKind};
use crate::AppState;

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

/// 统一处理 thumbnail/resampled 请求
async fn serve_variant(state: &AppState, id: BlobId, kind: VariantKind) -> AppResult<Response> {
    let blob = db::blobs::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    if !kind.supports_mime(&blob.mime) {
        // resampled 对非图片：降级返回原图
        if kind == VariantKind::Resampled {
            let data = state.blob_store.read(&blob.storage_key()).await?;
            return Ok(([(header::CONTENT_TYPE, blob.mime.clone())], Body::from(data)).into_response());
        }
        return Err(AppError::NotFound);
    }

    let key = kind.key_for_hash(&blob.content_hash);

    // 1. 变体已存在
    if let Ok(data) = state.blob_store.read(&key).await {
        return Ok((
            [(header::CONTENT_TYPE, "image/webp".to_string())],
            Body::from(data),
        )
            .into_response());
    }

    // 2. 按需生成
    if ensure_variant(
        &state.blob_store,
        &state.db,
        id,
        &blob.content_hash,
        &blob.mime,
        kind,
    )
    .await
    {
        let data = state
            .blob_store
            .read(&key)
            .await
            .map_err(|_| AppError::NotFound)?;
        return Ok((
            [(header::CONTENT_TYPE, "image/webp".to_string())],
            Body::from(data),
        )
            .into_response());
    }

    let kind_name = match kind {
        VariantKind::Thumbnail => "thumbnail",
        VariantKind::Resampled => "resampled",
    };
    tracing::warn!(blob_id = %id, mime = %blob.mime, kind = kind_name, "变体不存在且无法生成，返回 404");
    Err(AppError::NotFound)
}

/// 上传文件：multipart，创建 blob + file 节点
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

        let blob_id = match db::blobs::find_by_hash(&state.db, &content_hash).await? {
            Some(existing) => existing.id,
            None => {
                let blob = ServerBlob {
                    fact: BlobFact {
                        id: BlobId::new(),
                        content_hash: content_hash.clone(),
                        size_bytes: size,
                        mime: mime.clone(),
                        ext,
                        created_at: Utc::now(),
                    },
                    thumbnail_status: VariantStatus::initial_thumbnail(&mime),
                    resampled_status: VariantStatus::initial_resampled(&mime),
                };
                db::blobs::insert(&state.db, &blob).await?;
                spawn_background_variants(state.clone(), blob.id, content_hash, mime.clone());
                blob.id
            }
        };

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

/// 客户端同步上传（使用客户端指定的 blob_id），幂等
pub async fn put_blob_with_id(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> AppResult<Json<()>> {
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

    let blob = ServerBlob {
        fact: BlobFact {
            id,
            content_hash: content_hash.clone(),
            size_bytes: body.len() as i64,
            mime: mime.clone(),
            ext,
            created_at: Utc::now(),
        },
        thumbnail_status: VariantStatus::initial_thumbnail(&mime),
        resampled_status: VariantStatus::initial_resampled(&mime),
    };
    db::blobs::insert(&state.db, &blob).await?;
    spawn_background_variants(state.clone(), id, content_hash, mime);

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
            (header::CONTENT_TYPE, blob.mime.clone()),
            (header::CONTENT_LENGTH, data.len().to_string()),
        ],
        Body::from(data),
    ))
}

/// 缩略图
pub async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    serve_variant(&state, id, VariantKind::Thumbnail).await
}

/// Resampled 版本（图片降采样；非图片降级返回原图）
pub async fn resampled(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<impl IntoResponse> {
    serve_variant(&state, id, VariantKind::Resampled).await
}
