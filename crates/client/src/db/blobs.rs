use chrono::Utc;
use domain::{Blob, BlobId, VariantStatus};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::tree::BlobInfo;

fn uuid_from_blob(data: Vec<u8>) -> anyhow::Result<Uuid> {
    let bytes: [u8; 16] = data
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid UUID BLOB length"))?;
    Ok(Uuid::from_bytes(bytes))
}

fn ts_millis(dt: chrono::DateTime<Utc>) -> i64 {
    dt.timestamp_millis()
}

fn ts_from(millis: i64) -> chrono::DateTime<Utc> {
    chrono::DateTime::from_timestamp_millis(millis).unwrap_or_else(|| Utc::now())
}

#[derive(sqlx::FromRow)]
struct BlobRow {
    id: Vec<u8>,
    content_hash: String,
    size_bytes: i64,
    mime: String,
    ext: String,
    created_at: i64,
    #[allow(dead_code)]
    needs_upload: i32,
}

impl BlobRow {
    fn into_blob(self) -> anyhow::Result<Blob> {
        let mime = self.mime.clone();
        Ok(Blob {
            id: BlobId(uuid_from_blob(self.id)?),
            content_hash: self.content_hash,
            size_bytes: self.size_bytes,
            mime,
            ext: self.ext,
            // 客户端不存储服务端变体状态，按 MIME 推导初始值
            thumbnail_status: VariantStatus::initial_thumbnail(&self.mime),
            resampled_status: VariantStatus::initial_resampled(&self.mime),
            created_at: ts_from(self.created_at),
        })
    }
}

pub async fn insert(pool: &SqlitePool, blob: &Blob) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO blobs (id, content_hash, size_bytes, mime, ext, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(blob.id.0.as_bytes().as_slice())
    .bind(&blob.content_hash)
    .bind(blob.size_bytes)
    .bind(&blob.mime)
    .bind(&blob.ext)
    .bind(ts_millis(blob.created_at))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn find_by_id(pool: &SqlitePool, id: BlobId) -> anyhow::Result<Option<Blob>> {
    let row = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_blob()).transpose()
}

pub async fn find_by_hash(pool: &SqlitePool, hash: &str) -> anyhow::Result<Option<Blob>> {
    let row = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs WHERE content_hash = ?")
        .bind(hash)
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_blob()).transpose()
}

/// 从服务端同步 blob（blob 视为 immutable，不更新服务端内部变体状态）
pub async fn upsert_from_server(pool: &SqlitePool, blob: &Blob) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO blobs (id, content_hash, size_bytes, mime, ext, created_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
           ext = COALESCE(NULLIF(excluded.ext, ''), blobs.ext)",
    )
    .bind(blob.id.0.as_bytes().as_slice())
    .bind(&blob.content_hash)
    .bind(blob.size_bytes)
    .bind(&blob.mime)
    .bind(&blob.ext)
    .bind(ts_millis(blob.created_at))
    .execute(pool)
    .await?;
    Ok(())
}

/// 标记为需要上传
pub async fn mark_needs_upload(pool: &SqlitePool, id: BlobId) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET needs_upload = 1 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn clear_needs_upload(pool: &SqlitePool, id: BlobId) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET needs_upload = 0 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

/// 需要上传的 blob 列表：(blob_id, mime, content_hash)
pub async fn list_needs_upload(pool: &SqlitePool) -> anyhow::Result<Vec<(BlobId, String, String)>> {
    let rows: Vec<(Vec<u8>, String, String)> =
        sqlx::query_as("SELECT id, mime, content_hash FROM blobs WHERE needs_upload = 1")
            .fetch_all(pool)
            .await?;

    rows.into_iter()
        .map(|(id_bytes, mime, hash)| {
            let id = BlobId(uuid_from_blob(id_bytes)?);
            Ok((id, mime, hash))
        })
        .collect()
}

/// 加载所有 blob 信息（用于构建内存树）
pub async fn list_all_for_tree(pool: &SqlitePool) -> anyhow::Result<Vec<(BlobId, BlobInfo)>> {
    let rows = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs")
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| {
            let info = BlobInfo {
                content_hash: r.content_hash.clone(),
                mime: r.mime.clone(),
            };
            let id = BlobId(uuid_from_blob(r.id)?);
            Ok((id, info))
        })
        .collect()
}
