use chrono::{DateTime, Utc};
use domain::{BlobFact, BlobId, ServerBlob, VariantStatus};
use sqlx::SqlitePool;
use uuid::Uuid;

fn uuid_from_blob(data: Vec<u8>) -> anyhow::Result<Uuid> {
    let bytes: [u8; 16] = data
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid UUID BLOB length"))?;
    Ok(Uuid::from_bytes(bytes))
}

fn ts_to_millis(dt: DateTime<Utc>) -> i64 {
    dt.timestamp_millis()
}

fn ts_from_millis(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(millis).unwrap_or_else(|| Utc::now())
}

#[derive(sqlx::FromRow)]
struct BlobRow {
    id: Vec<u8>,
    content_hash: String,
    size_bytes: i64,
    mime: String,
    ext: String,
    thumbnail_status: i32,
    resampled_status: i32,
    created_at: i64,
}

impl BlobRow {
    fn into_blob(self) -> anyhow::Result<ServerBlob> {
        Ok(ServerBlob {
            fact: BlobFact {
                id: BlobId(uuid_from_blob(self.id)?),
                content_hash: self.content_hash,
                size_bytes: self.size_bytes,
                mime: self.mime,
                ext: self.ext,
                created_at: ts_from_millis(self.created_at),
            },
            thumbnail_status: VariantStatus::from_i32(self.thumbnail_status),
            resampled_status: VariantStatus::from_i32(self.resampled_status),
        })
    }
}

pub async fn insert(pool: &SqlitePool, blob: &ServerBlob) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO blobs (id, content_hash, size_bytes, mime, ext, thumbnail_status, resampled_status, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(blob.id.0.as_bytes().as_slice())
    .bind(&blob.content_hash)
    .bind(blob.size_bytes)
    .bind(&blob.mime)
    .bind(&blob.ext)
    .bind(blob.thumbnail_status as i32)
    .bind(blob.resampled_status as i32)
    .bind(ts_to_millis(blob.created_at))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn find_by_hash(pool: &SqlitePool, hash: &str) -> anyhow::Result<Option<ServerBlob>> {
    let row = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs WHERE content_hash = ?")
        .bind(hash)
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_blob()).transpose()
}

pub async fn find_by_id(pool: &SqlitePool, id: BlobId) -> anyhow::Result<Option<ServerBlob>> {
    let row = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_blob()).transpose()
}

pub async fn list_all(pool: &SqlitePool) -> anyhow::Result<Vec<ServerBlob>> {
    let rows = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs")
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(|r| r.into_blob()).collect()
}

/// 设置缩略图状态（变体生成完成或确认不可能时调用）
pub async fn set_thumbnail_status(
    pool: &SqlitePool,
    id: BlobId,
    status: VariantStatus,
) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET thumbnail_status = ? WHERE id = ?")
        .bind(status as i32)
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

/// 设置 resampled 状态
pub async fn set_resampled_status(
    pool: &SqlitePool,
    id: BlobId,
    status: VariantStatus,
) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET resampled_status = ? WHERE id = ?")
        .bind(status as i32)
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}
