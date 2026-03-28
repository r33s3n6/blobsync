use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{BlobId, NodeId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum NodeType {
    Folder = 0,
    File = 1,
}

/// 文件夹内子节点的排序方式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum SortOrder {
    NameAsc = 0,
    NameDesc = 1,
    CreatedAtAsc = 2,
    CreatedAtDesc = 3,
    RatingDesc = 4,
    SizeAsc = 5,
    SizeDesc = 6,
}

impl Default for SortOrder {
    fn default() -> Self {
        Self::NameAsc
    }
}

impl SortOrder {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::NameAsc,
            1 => Self::NameDesc,
            2 => Self::CreatedAtAsc,
            3 => Self::CreatedAtDesc,
            4 => Self::RatingDesc,
            5 => Self::SizeAsc,
            6 => Self::SizeDesc,
            _ => Self::NameAsc,
        }
    }
}

/// 核心实体：统一表示文件夹和文件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub parent_id: Option<NodeId>,
    pub name: String,
    pub node_type: NodeType,
    /// 文件引用的 blob（仅 File 有值）
    pub blob_id: Option<BlobId>,
    /// 文件夹的子节点排序方式
    pub sort_order: SortOrder,
    pub remark: Option<String>,
    pub tags: Vec<String>,
    /// 评分 1-5，None 表示未评
    pub rating: Option<i32>,
    pub version: i64,
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 按指定排序方式对节点列表排序，文件夹始终排在前面
pub fn sort_nodes(nodes: &mut [Node], sort: SortOrder) {
    nodes.sort_by(|a, b| {
        let type_ord = (a.node_type as i32).cmp(&(b.node_type as i32));
        if type_ord != std::cmp::Ordering::Equal {
            return type_ord;
        }
        match sort {
            SortOrder::NameAsc => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortOrder::NameDesc => b.name.to_lowercase().cmp(&a.name.to_lowercase()),
            SortOrder::CreatedAtAsc => a.created_at.cmp(&b.created_at),
            SortOrder::CreatedAtDesc => b.created_at.cmp(&a.created_at),
            SortOrder::RatingDesc => {
                let ra = a.rating.unwrap_or(0);
                let rb = b.rating.unwrap_or(0);
                rb.cmp(&ra)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            }
            SortOrder::SizeAsc | SortOrder::SizeDesc => {
                a.name.to_lowercase().cmp(&b.name.to_lowercase())
            }
        }
    });
}
