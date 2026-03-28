use serde::{Deserialize, Serialize};

/// 客户端节点与服务端的同步状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum SyncStatus {
    /// 与服务端一致
    Synced = 0,
    /// 仅存在于本地（未推送）
    LocalOnly = 1,
    /// 本地有修改，待推送
    Modified = 2,
    /// 本地标记删除，待推送
    PendingDelete = 3,
}

/// 统一的缓存层级，同时用于 content_tier（实际缓存）和 pin_level（期望保留）
/// - content_tier: 本地实际已缓存的最高层级
/// - pin_level: 期望本地至少保留的层级。None 表示"继承父级设置"（根节点默认无 pin）
/// 文件夹和文件均可设置 pin_level，深层设置覆盖浅层
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(i32)]
pub enum CacheTier {
    /// content_tier: 无本地内容；pin_level: 继承父级（根节点=无 pin）
    None = 0,
    /// 有 resampled 版本（1280px WebP）
    Resampled = 1,
    /// 有原始文件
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
