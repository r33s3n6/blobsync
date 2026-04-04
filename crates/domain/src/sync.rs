use serde::{Deserialize, Serialize};

use crate::{Node, NodeId, SortOrder};

/// 客户端节点与服务端的同步状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum SyncStatus {
    Synced = 0,
    LocalOnly = 1,
    Modified = 2,
    PendingDelete = 3,
    ConflictLocal = 4,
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
            4 => Self::ConflictLocal,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum NodeChangeKind {
    Create = 0,
    Update = 1,
    Delete = 2,
    Move = 3,
}

impl NodeChangeKind {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::Create,
            1 => Self::Update,
            2 => Self::Delete,
            3 => Self::Move,
            _ => Self::Update,
        }
    }

    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

pub type NullablePatch<T> = Option<Option<T>>;

pub fn deserialize_nullable_patch<'de, D, T>(de: D) -> Result<NullablePatch<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    serde::Deserialize::deserialize(de).map(Some)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NodeMetadataPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_nullable_patch",
        skip_serializing_if = "Option::is_none"
    )]
    pub remark: NullablePatch<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_nullable_patch",
        skip_serializing_if = "Option::is_none"
    )]
    pub rating: NullablePatch<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<SortOrder>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MoveNodePayload {
    pub new_parent_id: Option<NodeId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum PushOperationPayload {
    Create(Node),
    UpdateMetadata(NodeMetadataPatch),
    Delete,
    Move(MoveNodePayload),
}

impl PushOperationPayload {
    pub fn kind(&self) -> NodeChangeKind {
        match self {
            Self::Create(_) => NodeChangeKind::Create,
            Self::UpdateMetadata(_) => NodeChangeKind::Update,
            Self::Delete => NodeChangeKind::Delete,
            Self::Move(_) => NodeChangeKind::Move,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushOperation {
    pub op_id: String,
    pub node_id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_seq: Option<i64>,
    pub payload: PushOperationPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushRequest {
    pub ops: Vec<PushOperation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushResultStatus {
    Applied,
    Conflict,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushErrorCode {
    NodeNotFound,
    ParentNotFound,
    ParentNotFolder,
    WouldCycle,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushResult {
    pub op_id: String,
    pub status: PushResultStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<PushErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushResponse {
    pub results: Vec<PushResult>,
}
