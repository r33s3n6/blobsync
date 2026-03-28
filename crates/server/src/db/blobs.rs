use chrono::{DateTime, Utc};
use domain::{Blob, BlobId};
use sqlx::SqlitePool;
use uuid::Uuid;

// ---- 辅助转换 ----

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

// ---- 行映射 ----

#[derive(sqlx::FromRow)]
struct BlobRow {
    id: Vec<u8>,
    content_hash: String,
    size_bytes: i64,
    mime: String,
    ext: String,
    created_at: i64,
}

impl BlobRow {
    fn into_blob(self) -> anyhow::Result<Blob> {
        Ok(Blob {
            id: BlobId(uuid_from_blob(self.id)?),
            content_hash: self.content_hash,
            size_bytes: self.size_bytes,
            mime: self.mime,
            ext: self.ext,
            created_at: ts_from_millis(self.created_at),
        })
    }
}

// ---- 操作 ----

pub async fn insert(pool: &SqlitePool, blob: &Blob) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO blobs (id, content_hash, size_bytes, mime, ext, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(blob.id.0.as_bytes().as_slice())
    .bind(&blob.content_hash)
    .bind(blob.size_bytes)
    .bind(&blob.mime)
    .bind(&blob.ext)
    .bind(ts_to_millis(blob.created_at))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn find_by_hash(pool: &SqlitePool, hash: &str) -> anyhow::Result<Option<Blob>> {
    let row = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs WHERE content_hash = ?")
        .bind(hash)
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_blob()).transpose()
}

pub async fn find_by_id(pool: &SqlitePool, id: BlobId) -> anyhow::Result<Option<Blob>> {
    let row = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_blob()).transpose()
}

pub async fn list_all(pool: &SqlitePool) -> anyhow::Result<Vec<Blob>> {
    let rows = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs")
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(|r| r.into_blob()).collect()
}
