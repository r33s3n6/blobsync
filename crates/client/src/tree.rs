use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use domain::{BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, sort_nodes};

use crate::db::nodes::ClientNode;

/// blob 的元数据和缓存状态（从 blobs 表加载）
#[derive(Clone, Default)]
pub struct BlobInfo {
    pub mime: String,
    pub has_original: bool,
    pub has_resampled: bool,
    pub has_thumbnail: bool,
}

impl BlobInfo {
    /// 推算 content_tier：取最高已存在的层级
    pub fn content_tier(&self) -> CacheTier {
        if self.has_original {
            CacheTier::Full
        } else if self.has_resampled {
            CacheTier::Resampled
        } else {
            CacheTier::None
        }
    }
}

/// 内存中的节点树和 blob 元数据
/// 所有读操作 O(1)，写操作 write-through（先更新内存，持久化由调用者负责）
#[derive(Clone)]
pub struct NodeTree {
    inner: Arc<RwLock<TreeData>>,
}

struct TreeData {
    /// 所有活跃节点（未删除）
    nodes: HashMap<NodeId, ClientNode>,
    /// parent_id → 子节点 ID 列表
    children: HashMap<Option<NodeId>, Vec<NodeId>>,
    /// blob_id → blob 元数据和缓存状态
    blobs: HashMap<BlobId, BlobInfo>,
}

impl TreeData {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            children: HashMap::new(),
            blobs: HashMap::new(),
        }
    }

    /// 重建 children 索引
    fn rebuild_children_index(&mut self) {
        self.children.clear();
        for (id, cn) in &self.nodes {
            self.children
                .entry(cn.node.parent_id)
                .or_default()
                .push(*id);
        }
    }

    /// 计算文件夹封面：该文件夹下按名称排序的第一张图片的 blob_id
    fn compute_cover(&self, folder_id: NodeId) -> Option<BlobId> {
        let child_ids = self.children.get(&Some(folder_id))?;
        let mut candidates: Vec<(&Node, BlobId)> = child_ids
            .iter()
            .filter_map(|id| self.nodes.get(id))
            .filter(|cn| cn.node.node_type == NodeType::File && !cn.node.deleted)
            .filter_map(|cn| {
                let bid = cn.node.blob_id?;
                let info = self.blobs.get(&bid)?;
                if info.mime.starts_with("image/") || info.mime.starts_with("video/") {
                    Some((&cn.node, bid))
                } else {
                    None
                }
            })
            .collect();
        candidates.sort_by(|a, b| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()));
        candidates.first().map(|(_, bid)| *bid)
    }
}

impl NodeTree {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(TreeData::new())),
        }
    }

    /// 从已加载的节点列表构建树
    pub fn load(&self, nodes: Vec<ClientNode>, blobs: Vec<(BlobId, BlobInfo)>) {
        let mut data = self.inner.write().unwrap();
        data.nodes.clear();
        data.blobs.clear();

        for cn in nodes {
            data.nodes.insert(cn.node.id, cn);
        }
        for (bid, info) in blobs {
            data.blobs.insert(bid, info);
        }
        data.rebuild_children_index();
    }

    /// 更新单个 blob 的缓存状态（下载完成后调用）
    pub fn update_blob_info(&self, blob_id: BlobId, info: BlobInfo) {
        let mut data = self.inner.write().unwrap();
        data.blobs.insert(blob_id, info);
    }

    /// 标记缩略图可用状态（单条）
    pub fn set_thumb_available(&self, blob_id: BlobId, available: bool) {
        let mut data = self.inner.write().unwrap();
        if let Some(info) = data.blobs.get_mut(&blob_id) {
            info.has_thumbnail = available;
        } else {
            data.blobs.insert(blob_id, BlobInfo {
                has_thumbnail: available,
                ..Default::default()
            });
        }
    }

    /// 批量更新缩略图可用状态
    pub fn set_thumb_available_batch(&self, entries: Vec<(BlobId, bool)>) {
        let mut data = self.inner.write().unwrap();
        for (bid, avail) in entries {
            if let Some(info) = data.blobs.get_mut(&bid) {
                info.has_thumbnail = avail;
            } else {
                data.blobs.insert(bid, BlobInfo {
                    has_thumbnail: avail,
                    ..Default::default()
                });
            }
        }
    }

    // ---- 读操作（全部从内存） ----

    pub fn list_roots(&self) -> Vec<ClientNode> {
        let data = self.inner.read().unwrap();
        let ids = match data.children.get(&None) {
            Some(ids) => ids.clone(),
            None => return vec![],
        };
        let mut result: Vec<ClientNode> = ids
            .iter()
            .filter_map(|id| data.nodes.get(id))
            .cloned()
            .collect();
        self.enrich_nodes(&data, &mut result);
        result
    }

    pub fn list_children(&self, parent_id: NodeId, sort: SortOrder) -> Vec<ClientNode> {
        let data = self.inner.read().unwrap();
        let ids = match data.children.get(&Some(parent_id)) {
            Some(ids) => ids.clone(),
            None => return vec![],
        };
        let mut result: Vec<ClientNode> = ids
            .iter()
            .filter_map(|id| data.nodes.get(id))
            .cloned()
            .collect();

        // 排序
        let mut inner: Vec<Node> = result.iter().map(|c| c.node.clone()).collect();
        sort_nodes(&mut inner, sort);
        let id_order: Vec<NodeId> = inner.iter().map(|n| n.id).collect();
        result.sort_by_key(|c| {
            id_order
                .iter()
                .position(|&id| id == c.node.id)
                .unwrap_or(usize::MAX)
        });

        self.enrich_nodes(&data, &mut result);
        result
    }

    pub fn get_by_id(&self, id: NodeId) -> Option<ClientNode> {
        let data = self.inner.read().unwrap();
        let mut node = data.nodes.get(&id)?.clone();
        self.enrich_single(&data, &mut node);
        Some(node)
    }

    pub fn search(&self, q: &str) -> Vec<ClientNode> {
        let data = self.inner.read().unwrap();
        let q_lower = q.to_lowercase();
        let mut result: Vec<ClientNode> = data
            .nodes
            .values()
            .filter(|cn| {
                cn.node.name.to_lowercase().contains(&q_lower)
                    || cn
                        .node
                        .remark
                        .as_deref()
                        .map(|r| r.to_lowercase().contains(&q_lower))
                        .unwrap_or(false)
            })
            .cloned()
            .collect();
        self.enrich_nodes(&data, &mut result);
        result
    }

    pub fn get_blob_mime(&self, blob_id: BlobId) -> Option<String> {
        let data = self.inner.read().unwrap();
        data.blobs.get(&blob_id).map(|i| i.mime.clone())
    }

    /// 计算节点的有效 pin_level：向上遍历直到找到非 None 的 pin_level
    /// 返回 None 表示整条路径都未设置 pin（等同于不 pin）
    pub fn effective_pin_level(&self, id: NodeId) -> CacheTier {
        let data = self.inner.read().unwrap();
        Self::compute_effective_pin(&data, id)
    }

    /// 找出所有 pin 不满足的文件节点：effective_pin > content_tier
    /// 返回 (node_id, blob_id, effective_pin, content_tier)
    pub fn list_pin_unsatisfied(&self) -> Vec<(NodeId, BlobId, CacheTier, CacheTier)> {
        let data = self.inner.read().unwrap();
        let mut result = Vec::new();
        for (id, cn) in &data.nodes {
            if cn.node.node_type != NodeType::File || cn.node.deleted {
                continue;
            }
            let Some(blob_id) = cn.node.blob_id else {
                continue;
            };
            let effective = Self::compute_effective_pin(&data, *id);
            if effective == CacheTier::None {
                continue;
            }
            // 从 blob info 推算 content_tier
            let current = data.blobs.get(&blob_id)
                .map(|i| i.content_tier())
                .unwrap_or(CacheTier::None);
            if current < effective {
                result.push((*id, blob_id, effective, current));
            }
        }
        result
    }

    /// 内部：在已持有读锁的情况下计算 effective_pin
    fn compute_effective_pin(data: &TreeData, id: NodeId) -> CacheTier {
        let mut current = id;
        loop {
            let Some(cn) = data.nodes.get(&current) else {
                return CacheTier::None;
            };
            if cn.pin_level != CacheTier::None {
                return cn.pin_level;
            }
            match cn.node.parent_id {
                Some(pid) => current = pid,
                None => return CacheTier::None,
            }
        }
    }

    // ---- 写操作（更新内存，持久化由外部负责） ----

    /// 插入或更新节点
    pub fn upsert(&self, cn: ClientNode) {
        let mut data = self.inner.write().unwrap();
        let id = cn.node.id;
        let parent_id = cn.node.parent_id;

        // 如果已存在且 parent 变了，需要更新 children 索引
        if let Some(old) = data.nodes.get(&id) {
            if old.node.parent_id != parent_id {
                let old_parent = old.node.parent_id;
                // 从旧 parent 移除
                if let Some(siblings) = data.children.get_mut(&old_parent) {
                    siblings.retain(|&nid| nid != id);
                }
                // 添加到新 parent
                data.children.entry(parent_id).or_default().push(id);
            }
        } else {
            // 新节点：添加到 children 索引
            data.children.entry(parent_id).or_default().push(id);
        }

        data.nodes.insert(id, cn);
    }

    /// 标记节点为已删除（从内存中移除）
    pub fn remove(&self, id: NodeId) {
        let mut data = self.inner.write().unwrap();
        if let Some(cn) = data.nodes.remove(&id) {
            if let Some(siblings) = data.children.get_mut(&cn.node.parent_id) {
                siblings.retain(|&nid| nid != id);
            }
            // 递归移除子节点
            if let Some(child_ids) = data.children.remove(&Some(id)) {
                for cid in child_ids {
                    data.nodes.remove(&cid);
                }
            }
        }
    }

    /// 注册 blob 元数据（从同步或导入获得）
    pub fn set_blob_mime(&self, blob_id: BlobId, mime: String) {
        let mut data = self.inner.write().unwrap();
        if let Some(info) = data.blobs.get_mut(&blob_id) {
            info.mime = mime;
        } else {
            data.blobs.insert(blob_id, BlobInfo {
                mime,
                ..Default::default()
            });
        }
    }

    /// 查找引用指定 blob 的所有节点 ID 及其 content_tier
    pub fn find_nodes_by_blob(&self, blob_id: BlobId) -> Vec<(NodeId, CacheTier)> {
        let data = self.inner.read().unwrap();
        data.nodes
            .iter()
            .filter(|(_, cn)| cn.node.blob_id == Some(blob_id))
            .map(|(id, cn)| (*id, cn.content_tier))
            .collect()
    }

    // ---- 内部辅助 ----

    fn enrich_nodes(&self, data: &TreeData, nodes: &mut [ClientNode]) {
        for node in nodes.iter_mut() {
            self.enrich_single(data, node);
        }
    }

    fn enrich_single(&self, data: &TreeData, node: &mut ClientNode) {
        if node.node.node_type == NodeType::Folder {
            node.cover_blob_id = data.compute_cover(node.node.id);
        }
        // content_tier 从 blob 缓存状态推算
        if let Some(blob_id) = node.node.blob_id {
            if let Some(info) = data.blobs.get(&blob_id) {
                node.content_tier = info.content_tier();
                node.has_thumbnail = info.has_thumbnail;
            }
        } else if let Some(cover_id) = node.cover_blob_id {
            if let Some(info) = data.blobs.get(&cover_id) {
                node.has_thumbnail = info.has_thumbnail;
            }
        }
        // 计算有效 pin 级别
        node.effective_pin = Self::compute_effective_pin(data, node.node.id);
        // pin 满足状态
        node.pin_satisfied = Self::compute_pin_satisfied(data, node);
    }

    /// 判断 pin 是否满足：
    /// - 文件：content_tier >= effective_pin
    /// - 文件夹：所有直接子文件节点的 pin 满足（递归检查子文件夹）
    fn compute_pin_satisfied(data: &TreeData, node: &ClientNode) -> bool {
        let effective = node.effective_pin;
        if effective == CacheTier::None {
            return true; // 无 pin 要求，视为满足
        }
        if node.node.node_type == NodeType::File {
            return node.content_tier >= effective;
        }
        // 文件夹：检查所有子节点
        Self::folder_pin_satisfied(data, node.node.id)
    }

    /// 递归检查文件夹下所有文件是否满足 pin
    fn folder_pin_satisfied(data: &TreeData, folder_id: NodeId) -> bool {
        let Some(child_ids) = data.children.get(&Some(folder_id)) else {
            return true; // 空文件夹
        };
        for &cid in child_ids {
            let Some(cn) = data.nodes.get(&cid) else {
                continue;
            };
            if cn.node.deleted {
                continue;
            }
            let ep = Self::compute_effective_pin(data, cid);
            if ep == CacheTier::None {
                continue;
            }
            if cn.node.node_type == NodeType::File {
                // 从 blob info 推算 content_tier
                let current = cn.node.blob_id
                    .and_then(|bid| data.blobs.get(&bid))
                    .map(|i| i.content_tier())
                    .unwrap_or(CacheTier::None);
                if current < ep {
                    return false;
                }
            } else {
                // 子文件夹递归
                if !Self::folder_pin_satisfied(data, cid) {
                    return false;
                }
            }
        }
        true
    }
}
