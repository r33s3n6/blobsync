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

    pub fn initial_thumbnail(mime: &str) -> Self {
        if mime_supports_thumbnail(mime) {
            Self::Pending
        } else {
            Self::None
        }
    }

    pub fn initial_resampled(mime: &str) -> Self {
        if mime_supports_resampled(mime) {
            Self::Pending
        } else {
            Self::None
        }
    }
}

/// 与同步协议共享的 blob 不可变事实。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlobFact {
    pub id: BlobId,
    pub content_hash: String,
    pub size_bytes: i64,
    pub mime: String,
    pub ext: String,
    pub created_at: DateTime<Utc>,
}

impl BlobFact {
    pub fn storage_key(&self) -> String {
        hash_to_path(&self.content_hash)
    }

    pub fn thumbnail_key(&self) -> String {
        thumbnail_key_for_hash(&self.content_hash)
    }

    pub fn resampled_key(&self) -> String {
        resampled_key_for_hash(&self.content_hash)
    }
}

/// 服务端本地 blob 记录：事实字段 + 派生变体状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerBlob {
    #[serde(flatten)]
    pub fact: BlobFact,
    pub thumbnail_status: VariantStatus,
    pub resampled_status: VariantStatus,
}

impl ServerBlob {
    pub fn storage_key(&self) -> String {
        self.fact.storage_key()
    }

    pub fn thumbnail_key(&self) -> String {
        self.fact.thumbnail_key()
    }

    pub fn resampled_key(&self) -> String {
        self.fact.resampled_key()
    }
}

impl From<&ServerBlob> for BlobFact {
    fn from(blob: &ServerBlob) -> Self {
        blob.fact.clone()
    }
}

impl std::ops::Deref for ServerBlob {
    type Target = BlobFact;

    fn deref(&self) -> &Self::Target {
        &self.fact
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

/// content_hash -> 原始文件存储相对路径
pub fn hash_to_path(hash: &str) -> String {
    format!("{}/{}/{}", &hash[..2], &hash[2..4], hash)
}

/// content_hash -> 缩略图存储相对路径
pub fn thumbnail_key_for_hash(hash: &str) -> String {
    format!("_thumb/{}/{}/{}.webp", &hash[..2], &hash[2..4], hash)
}

/// content_hash -> resampled 存储相对路径
pub fn resampled_key_for_hash(hash: &str) -> String {
    format!("_resampled/{}/{}/{}.webp", &hash[..2], &hash[2..4], hash)
}