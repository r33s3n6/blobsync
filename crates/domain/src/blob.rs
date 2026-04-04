use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::BlobId;

/// 变体（缩略图/resampled）生成状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum VariantStatus {
    /// 不可能生成（MIME 类型不支持）
    None = 0,
    /// 等待生成（已排队或后台任务尚未完成）
    Pending = 1,
    /// 已生成
    Done = 2,
}

impl Default for VariantStatus {
    fn default() -> Self {
        Self::None
    }
}

impl VariantStatus {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::None,
            1 => Self::Pending,
            2 => Self::Done,
            _ => Self::None,
        }
    }

    /// 根据 MIME 类型确定初始缩略图状态
    pub fn initial_thumbnail(mime: &str) -> Self {
        if mime_supports_thumbnail(mime) {
            Self::Pending
        } else {
            Self::None
        }
    }

    /// 根据 MIME 类型确定初始 resampled 状态
    pub fn initial_resampled(mime: &str) -> Self {
        if mime_supports_resampled(mime) {
            Self::Pending
        } else {
            Self::None
        }
    }
}

/// MIME 类型是否支持缩略图（图片或视频）
pub fn mime_supports_thumbnail(mime: &str) -> bool {
    mime.starts_with("image/") || mime.starts_with("video/")
}

/// MIME 类型是否支持 resampled（仅图片）
pub fn mime_supports_resampled(mime: &str) -> bool {
    mime.starts_with("image/")
}

/// Blob 内容元数据，与 Node 解耦。content_hash 去重。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Blob {
    pub id: BlobId,
    pub content_hash: String,
    pub size_bytes: i64,
    pub mime: String,
    /// 文件扩展名（不含点号，如 "png", "mp4"），不可变
    pub ext: String,
    /// 服务端缩略图生成状态
    pub thumbnail_status: VariantStatus,
    /// 服务端 resampled 生成状态
    pub resampled_status: VariantStatus,
    pub created_at: DateTime<Utc>,
}

impl Blob {
    /// 原始文件存储路径，按 content_hash 确定性推导
    pub fn storage_key(&self) -> String {
        hash_to_path(&self.content_hash)
    }

    /// 缩略图存储路径（webp）
    pub fn thumbnail_key(&self) -> String {
        thumbnail_key_for_hash(&self.content_hash)
    }

    /// resampled 版本存储路径（webp）
    pub fn resampled_key(&self) -> String {
        resampled_key_for_hash(&self.content_hash)
    }
}

/// content_hash → 原始文件存储相对路径
pub fn hash_to_path(hash: &str) -> String {
    format!("{}/{}/{}", &hash[..2], &hash[2..4], hash)
}

/// content_hash → 缩略图存储相对路径
pub fn thumbnail_key_for_hash(hash: &str) -> String {
    format!("_thumb/{}/{}/{}.webp", &hash[..2], &hash[2..4], hash)
}

/// content_hash → resampled 存储相对路径
pub fn resampled_key_for_hash(hash: &str) -> String {
    format!("_resampled/{}/{}/{}.webp", &hash[..2], &hash[2..4], hash)
}
