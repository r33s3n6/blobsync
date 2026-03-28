use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::BlobId;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Blob {
    pub id: BlobId,
    pub content_hash: String,
    pub size_bytes: i64,
    pub mime: String,
    /// 文件扩展名（不含点号，如 "png", "mp4"），不可变
    pub ext: String,
    pub created_at: DateTime<Utc>,
}

impl Blob {
    /// 原始文件存储路径（相对于 blob store root），按 content hash 寻址
    pub fn storage_key(&self) -> String {
        let h = &self.content_hash;
        format!("{}/{}/{}", &h[..2], &h[2..4], h)
    }

    /// 缩略图存储路径（webp），按 content hash 寻址，可推导无需存储
    pub fn thumbnail_key(&self) -> String {
        let h = &self.content_hash;
        format!("_thumb/{}/{}/{}.webp", &h[..2], &h[2..4], h)
    }

    /// resampled 版本存储路径（1280px webp），按 content hash 寻址
    pub fn resampled_key(&self) -> String {
        let h = &self.content_hash;
        format!("_resampled/{}/{}/{}.webp", &h[..2], &h[2..4], h)
    }
}
