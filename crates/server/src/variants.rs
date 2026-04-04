use domain::{
    mime_supports_resampled, mime_supports_thumbnail, resampled_key_for_hash,
    thumbnail_key_for_hash, BlobId, VariantStatus,
};
use sqlx::SqlitePool;

use crate::blob_store::BlobStore;
use crate::db;
use crate::AppState;

/// 变体类型，统一 thumbnail/resampled 的处理逻辑
#[derive(Clone, Copy, PartialEq)]
pub enum VariantKind {
    Thumbnail,
    Resampled,
}

impl VariantKind {
    pub fn key_for_hash(&self, hash: &str) -> String {
        match self {
            Self::Thumbnail => thumbnail_key_for_hash(hash),
            Self::Resampled => resampled_key_for_hash(hash),
        }
    }

    pub fn supports_mime(&self, mime: &str) -> bool {
        match self {
            Self::Thumbnail => mime_supports_thumbnail(mime),
            Self::Resampled => mime_supports_resampled(mime),
        }
    }

    async fn update_db_status(&self, pool: &SqlitePool, id: BlobId, status: VariantStatus) {
        match self {
            Self::Thumbnail => {
                let _ = db::blobs::set_thumbnail_status(pool, id, status).await;
            }
            Self::Resampled => {
                let _ = db::blobs::set_resampled_status(pool, id, status).await;
            }
        }
    }
}

/// 从磁盘读取原始 blob 并生成指定变体，返回数据或 None
async fn generate(bs: &BlobStore, hash: &str, mime: &str, kind: VariantKind) -> Option<Vec<u8>> {
    if !kind.supports_mime(mime) {
        return None;
    }
    let storage_key = domain::hash_to_path(hash);

    if mime.starts_with("image/") {
        let data = match bs.read(&storage_key).await {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(hash = %hash, mime = %mime, "读取原始 blob 失败，无法生成变体: {e}");
                return None;
            }
        };
        match kind {
            VariantKind::Thumbnail => {
                match tokio::task::spawn_blocking(move || media::generate_thumbnail(&data)).await {
                    Ok(Ok(Some(data))) => Some(data),
                    Ok(Ok(None)) => {
                        tracing::warn!(hash = %hash, mime = %mime, "thumbnail 生成返回 None（图片无法解码）");
                        None
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(hash = %hash, mime = %mime, "生成 thumbnail 失败: {e}");
                        None
                    }
                    Err(e) => {
                        tracing::error!(hash = %hash, mime = %mime, "thumbnail spawn_blocking panicked: {e}");
                        None
                    }
                }
            }
            VariantKind::Resampled => {
                match tokio::task::spawn_blocking(move || media::generate_resampled(&data)).await {
                    Ok(Ok(Some(data))) => Some(data),
                    Ok(Ok(None)) => {
                        tracing::warn!(hash = %hash, mime = %mime, "resampled 生成返回 None（图片无法解码）");
                        None
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(hash = %hash, mime = %mime, "生成 resampled 失败: {e}");
                        None
                    }
                    Err(e) => {
                        tracing::error!(hash = %hash, mime = %mime, "resampled spawn_blocking panicked: {e}");
                        None
                    }
                }
            }
        }
    } else {
        // video，只支持 Thumbnail
        let video_path = bs.root().join(&storage_key);
        match media::generate_video_thumbnail(&video_path).await {
            Ok(Some(data)) => Some(data),
            Ok(None) => {
                tracing::warn!(hash = %hash, mime = %mime, "视频 thumbnail 生成返回 None");
                None
            }
            Err(e) => {
                tracing::warn!(hash = %hash, mime = %mime, "生成视频 thumbnail 失败: {e}");
                None
            }
        }
    }
}

/// 确保指定变体存在于磁盘，不存在则生成并存储。
/// 返回变体是否可用（已存在或刚生成成功）。
pub async fn ensure_variant(
    bs: &BlobStore,
    pool: &SqlitePool,
    blob_id: BlobId,
    hash: &str,
    mime: &str,
    kind: VariantKind,
) -> bool {
    let key = kind.key_for_hash(hash);
    if bs.exists(&key) {
        kind.update_db_status(pool, blob_id, VariantStatus::Done)
            .await;
        return true;
    }
    let kind_name = match kind {
        VariantKind::Thumbnail => "thumbnail",
        VariantKind::Resampled => "resampled",
    };
    tracing::debug!(blob_id = %blob_id, hash = %hash, mime = %mime, kind = kind_name, "开始生成变体");
    if let Some(data) = generate(bs, hash, mime, kind).await {
        if bs.store_with_key(&key, &data).await.is_ok() {
            kind.update_db_status(pool, blob_id, VariantStatus::Done)
                .await;
            tracing::info!(blob_id = %blob_id, kind = kind_name, bytes = data.len(), "变体生成并存储成功");
            return true;
        } else {
            tracing::error!(blob_id = %blob_id, kind = kind_name, "变体数据生成成功但存储失败");
        }
    } else {
        tracing::warn!(blob_id = %blob_id, hash = %hash, mime = %mime, kind = kind_name, "变体生成失败（generate 返回 None）");
    }
    false
}

/// 后台异步生成 blob 的所有变体（thumbnail + resampled）
pub fn spawn_background_variants(state: AppState, blob_id: BlobId, hash: String, mime: String) {
    tokio::spawn(async move {
        for kind in [VariantKind::Thumbnail, VariantKind::Resampled] {
            if kind.supports_mime(&mime) {
                let ok =
                    ensure_variant(&state.blob_store, &state.db, blob_id, &hash, &mime, kind).await;
                let kind_name = match kind {
                    VariantKind::Thumbnail => "thumbnail",
                    VariantKind::Resampled => "resampled",
                };
                if !ok {
                    tracing::warn!(blob_id = %blob_id, kind = kind_name, "后台变体生成失败");
                }
            }
        }
    });
}
