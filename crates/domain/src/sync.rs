use serde::{Deserialize, Serialize};

/// 客户端节点与服务端的同步状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum SyncStatus {
    Synced = 0,
    LocalOnly = 1,
    Modified = 2,
    PendingDelete = 3,
}

/// 统一缓存层级
/// - content_tier: 本地实际已缓存的最高层级（运行时从文件系统推导）
/// - pin_level: 期望本地至少保留的层级。None=继承父级（根节点默认无 pin）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(i32)]
pub enum CacheTier {
    None = 0,
    Resampled = 1,
    Full = 2,
}

impl Default for SyncStatus {
    fn default() -> Self {
        Self::Synced
    }
}

impl Default for CacheTier {
    fn default() -> Self {
        Self::None
    }
}

impl SyncStatus {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::Synced,
            1 => Self::LocalOnly,
            2 => Self::Modified,
            3 => Self::PendingDelete,
            _ => Self::Synced,
        }
    }
}

impl CacheTier {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::None,
            1 => Self::Resampled,
            2 => Self::Full,
            _ => Self::None,
        }
    }
}
