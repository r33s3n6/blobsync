use chrono::Utc;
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

/// 本地 blob 缓存状态（存储在 blobs 表中，路径由 content_hash 动态推算）
#[derive(Debug, Clone, Default)]
pub struct BlobCacheInfo {
    pub has_original: bool,
    pub has_resampled: bool,
    pub has_thumbnail: bool,
    pub needs_upload: bool,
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
    has_original: i32,
    has_resampled: i32,
    has_thumbnail: i32,
    needs_upload: i32,
}

impl BlobRow {
    fn into_blob(self) -> anyhow::Result<Blob> {
        Ok(Blob {
            id: BlobId(uuid_from_blob(self.id)?),
            content_hash: self.content_hash,
            size_bytes: self.size_bytes,
            mime: self.mime,
            ext: self.ext,
            created_at: ts_from(self.created_at),
        })
    }

    fn cache_info(&self) -> BlobCacheInfo {
        BlobCacheInfo {
            has_original: self.has_original != 0,
            has_resampled: self.has_resampled != 0,
            has_thumbnail: self.has_thumbnail != 0,
            needs_upload: self.needs_upload != 0,
        }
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

/// 批量 upsert（bootstrap/增量同步用）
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

/// 查询 blob 缓存状态
pub async fn get_cache_info(
    pool: &SqlitePool,
    id: BlobId,
) -> anyhow::Result<Option<BlobCacheInfo>> {
    let row = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.cache_info()))
}

/// 标记原始文件已下载到本地
pub async fn mark_has_original(pool: &SqlitePool, id: BlobId) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET has_original = 1 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

/// 标记 resampled 文件已下载到本地
pub async fn mark_has_resampled(pool: &SqlitePool, id: BlobId) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET has_resampled = 1 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

/// 标记缩略图已存在本地
pub async fn mark_has_thumbnail(pool: &SqlitePool, id: BlobId) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET has_thumbnail = 1 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

/// 标记为需要上传（本地导入时设置），同时置 has_original=1
pub async fn mark_needs_upload(pool: &SqlitePool, id: BlobId) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET needs_upload = 1, has_original = 1 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

/// 清除待上传标记（上传成功后调用）
pub async fn clear_needs_upload(pool: &SqlitePool, id: BlobId) -> anyhow::Result<()> {
    sqlx::query("UPDATE blobs SET needs_upload = 0 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

/// 找出所有需要上传到服务端的本地 blob，返回 (blob_id, mime, content_hash)
/// 路径由调用方用 BlobCache::original_path_for_hash 推算
pub async fn list_needs_upload(pool: &SqlitePool) -> anyhow::Result<Vec<(BlobId, String, String)>> {
    let rows: Vec<(Vec<u8>, String, String)> = sqlx::query_as(
        "SELECT id, mime, content_hash FROM blobs WHERE needs_upload = 1 AND has_original = 1",
    )
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|(id_bytes, mime, hash)| {
            let id = BlobId(uuid_from_blob(id_bytes)?);
            Ok((id, mime, hash))
        })
        .collect()
}

/// 批量加载所有 blob 元数据和缓存状态（用于树加载）
pub async fn list_all_with_cache(pool: &SqlitePool) -> anyhow::Result<Vec<(Blob, BlobCacheInfo)>> {
    let rows = sqlx::query_as::<_, BlobRow>("SELECT * FROM blobs")
        .fetch_all(pool)
        .await?;
    rows.into_iter()
        .map(|r| {
            let cache = r.cache_info();
            let blob = r.into_blob()?;
            Ok((blob, cache))
        })
        .collect()
}
