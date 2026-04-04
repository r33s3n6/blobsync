use std::collections::HashMap;
use std::sync::Arc;

use domain::{
    BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, mime_supports_thumbnail, sort_nodes,
};
use tokio::sync::RwLock;

use crate::cache::{BlobCache, CacheState};
use crate::db::nodes::ClientNode;

/// blob 的元数据（从 DB 加载，缓存状态由 BlobCache 提供）
#[derive(Clone, Default)]
pub struct BlobInfo {
    pub content_hash: String,
    pub mime: String,
}

/// 内存中的节点树
/// 所有读操作 O(1)，写操作 write-through
#[derive(Clone)]
pub struct NodeTree {
    inner: Arc<RwLock<TreeData>>,
}

struct TreeData {
    nodes: HashMap<NodeId, ClientNode>,
    children: HashMap<Option<NodeId>, Vec<NodeId>>,
    blobs: HashMap<BlobId, BlobInfo>,
    blob_nodes: HashMap<BlobId, Vec<NodeId>>,
}

impl TreeData {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            children: HashMap::new(),
            blobs: HashMap::new(),
            blob_nodes: HashMap::new(),
        }
    }

    fn rebuild_indexes(&mut self) {
        self.children.clear();
        self.blob_nodes.clear();
        for (id, cn) in &self.nodes {
            self.children
                .entry(cn.node.parent_id)
                .or_default()
                .push(*id);
            if let Some(blob_id) = cn.node.blob_id {
                self.blob_nodes.entry(blob_id).or_default().push(*id);
            }
        }
    }

    fn add_blob_ref(&mut self, node_id: NodeId, blob_id: Option<BlobId>) {
        if let Some(blob_id) = blob_id {
            self.blob_nodes.entry(blob_id).or_default().push(node_id);
        }
    }

    fn remove_blob_ref(&mut self, node_id: NodeId, blob_id: Option<BlobId>) {
        let Some(blob_id) = blob_id else {
            return;
        };
        let mut should_remove = false;
        if let Some(node_ids) = self.blob_nodes.get_mut(&blob_id) {
            node_ids.retain(|&id| id != node_id);
            should_remove = node_ids.is_empty();
        }
        if should_remove {
            self.blob_nodes.remove(&blob_id);
        }
    }

    /// 文件夹封面：按文件夹自身排序方式排序后的第一张图片/视频的 blob_id
    /// 排序行为与 list_children 保持一致
    fn compute_cover(&self, folder_id: NodeId) -> Option<BlobId> {
        let folder_sort = self.nodes.get(&folder_id)?.node.sort_order;
        let child_ids = self.children.get(&Some(folder_id))?;
        let candidates: Vec<(&Node, BlobId)> = child_ids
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
        // 克隆节点进行排序，与 list_children 逻辑一致
        let mut nodes: Vec<Node> = candidates.iter().map(|(n, _)| (*n).clone()).collect();
        sort_nodes(&mut nodes, folder_sort);
        let first_id = nodes.first().map(|n| n.id)?;
        candidates
            .iter()
            .find(|(n, _)| n.id == first_id)
            .map(|(_, bid)| *bid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveValidation {
    Valid,
    NodeMissing,
    ParentMissing,
    SelfTarget,
    ParentIsFile,
    DescendantTarget,
}

impl NodeTree {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(TreeData::new())),
        }
    }

    /// 从已加载的节点列表和 blob 信息构建树
    pub async fn load(&self, nodes: Vec<ClientNode>, blobs: Vec<(BlobId, BlobInfo)>) {
        let mut data = self.inner.write().await;
        data.nodes.clear();
        data.blobs.clear();

        for cn in nodes {
            data.nodes.insert(cn.node.id, cn);
        }
        for (bid, info) in blobs {
            data.blobs.insert(bid, info);
        }
        data.rebuild_indexes();
    }

    // ---- 读操作 ----

    pub async fn list_roots(&self, cache: &BlobCache) -> Vec<ClientNode> {
        let data = self.inner.read().await;
        let cache_states = cache.read_states().await;
        let ids = match data.children.get(&None) {
            Some(ids) => ids.clone(),
            None => return vec![],
        };
        let mut result: Vec<ClientNode> = ids
            .iter()
            .filter_map(|id| data.nodes.get(id))
            .cloned()
            .collect();
        Self::enrich_nodes(&data, &cache_states, &mut result);
        result
    }

    pub async fn list_children(
        &self,
        parent_id: NodeId,
        sort: SortOrder,
        cache: &BlobCache,
    ) -> Vec<ClientNode> {
        let data = self.inner.read().await;
        let cache_states = cache.read_states().await;
        let ids = match data.children.get(&Some(parent_id)) {
            Some(ids) => ids.clone(),
            None => return vec![],
        };
        let mut result: Vec<ClientNode> = ids
            .iter()
            .filter_map(|id| data.nodes.get(id))
            .cloned()
            .collect();

        // 按 sort_order 排序
        let mut inner: Vec<Node> = result.iter().map(|c| c.node.clone()).collect();
        sort_nodes(&mut inner, sort);
        let id_order: Vec<NodeId> = inner.iter().map(|n| n.id).collect();
        result.sort_by_key(|c| {
            id_order
                .iter()
                .position(|&id| id == c.node.id)
                .unwrap_or(usize::MAX)
        });

        Self::enrich_nodes(&data, &cache_states, &mut result);
        result
    }

    /// 按父节点自身排序方式列出子节点；父节点不存在时返回 None
    pub async fn list_children_for_parent(
        &self,
        parent_id: NodeId,
        cache: &BlobCache,
    ) -> Option<Vec<ClientNode>> {
        let data = self.inner.read().await;
        let sort = data.nodes.get(&parent_id)?.node.sort_order;
        let cache_states = cache.read_states().await;
        let ids = data
            .children
            .get(&Some(parent_id))
            .cloned()
            .unwrap_or_default();
        let mut result: Vec<ClientNode> = ids
            .iter()
            .filter_map(|id| data.nodes.get(id))
            .cloned()
            .collect();

        let mut inner: Vec<Node> = result.iter().map(|c| c.node.clone()).collect();
        sort_nodes(&mut inner, sort);
        let id_order: Vec<NodeId> = inner.iter().map(|n| n.id).collect();
        result.sort_by_key(|c| {
            id_order
                .iter()
                .position(|&id| id == c.node.id)
                .unwrap_or(usize::MAX)
        });

        Self::enrich_nodes(&data, &cache_states, &mut result);
        Some(result)
    }

    pub async fn get_by_id(&self, id: NodeId, cache: &BlobCache) -> Option<ClientNode> {
        let data = self.inner.read().await;
        let cache_states = cache.read_states().await;
        let mut node = data.nodes.get(&id)?.clone();
        Self::enrich_single(&data, &cache_states, &mut node);
        Some(node)
    }

    /// 读取树中缓存的节点快照，不做 cache 相关 enrich。
    pub async fn get_node_snapshot(&self, id: NodeId) -> Option<ClientNode> {
        let data = self.inner.read().await;
        data.nodes.get(&id).cloned()
    }

    /// 搜索（文本匹配，简单场景走内存）
    pub async fn search(&self, q: &str, cache: &BlobCache) -> Vec<ClientNode> {
        let data = self.inner.read().await;
        let cache_states = cache.read_states().await;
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
        Self::enrich_nodes(&data, &cache_states, &mut result);
        result
    }

    pub async fn get_blob_info(&self, blob_id: BlobId) -> Option<BlobInfo> {
        let data = self.inner.read().await;
        data.blobs.get(&blob_id).cloned()
    }

    pub async fn effective_pin_level(&self, id: NodeId) -> CacheTier {
        let data = self.inner.read().await;
        Self::compute_effective_pin(&data, id)
    }

    /// 在一次读锁内计算引用该 blob 的所有节点的最大有效 pin。
    pub async fn max_effective_pin_by_blob(&self, blob_id: BlobId) -> CacheTier {
        let data = self.inner.read().await;
        let Some(node_ids) = data.blob_nodes.get(&blob_id) else {
            return CacheTier::None;
        };
        node_ids.iter().fold(CacheTier::None, |max_pin, node_id| {
            max_pin.max(Self::compute_effective_pin(&data, *node_id))
        })
    }

    /// 校验移动目标是否合法，避免在上层反复 get_by_id 走祖先链。
    pub async fn validate_move_target(
        &self,
        node_id: NodeId,
        new_parent_id: Option<NodeId>,
    ) -> MoveValidation {
        let data = self.inner.read().await;
        if !data.nodes.contains_key(&node_id) {
            return MoveValidation::NodeMissing;
        }

        let Some(parent_id) = new_parent_id else {
            return MoveValidation::Valid;
        };
        if parent_id == node_id {
            return MoveValidation::SelfTarget;
        }

        let Some(parent) = data.nodes.get(&parent_id) else {
            return MoveValidation::ParentMissing;
        };
        if parent.node.node_type == NodeType::File {
            return MoveValidation::ParentIsFile;
        }

        let mut cursor = Some(parent_id);
        while let Some(current_id) = cursor {
            if current_id == node_id {
                return MoveValidation::DescendantTarget;
            }
            cursor = data
                .nodes
                .get(&current_id)
                .and_then(|node| node.node.parent_id);
        }

        MoveValidation::Valid
    }

    /// pin 不满足的文件：effective_pin > content_tier
    pub async fn list_pin_unsatisfied(
        &self,
        cache: &BlobCache,
    ) -> Vec<(NodeId, BlobId, CacheTier, CacheTier)> {
        let data = self.inner.read().await;
        let cache_states = cache.read_states().await;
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
            let current = data
                .blobs
                .get(&blob_id)
                .map(|info| BlobCache::content_tier_in(&cache_states, &info.content_hash))
                .unwrap_or(CacheTier::None);
            if current < effective {
                result.push((*id, blob_id, effective, current));
            }
        }
        result
    }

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

    // ---- 写操作 ----

    pub async fn upsert(&self, cn: ClientNode) {
        let mut data = self.inner.write().await;
        let id = cn.node.id;
        let parent_id = cn.node.parent_id;
        let new_blob_id = cn.node.blob_id;

        if let Some(old) = data.nodes.get(&id).cloned() {
            if old.node.parent_id != parent_id {
                let old_parent = old.node.parent_id;
                if let Some(siblings) = data.children.get_mut(&old_parent) {
                    siblings.retain(|&nid| nid != id);
                }
                data.children.entry(parent_id).or_default().push(id);
            }
            if old.node.blob_id != new_blob_id {
                data.remove_blob_ref(id, old.node.blob_id);
                data.add_blob_ref(id, new_blob_id);
            }
        } else {
            data.children.entry(parent_id).or_default().push(id);
            data.add_blob_ref(id, new_blob_id);
        }

        data.nodes.insert(id, cn);
    }

    pub async fn remove(&self, id: NodeId) {
        let mut data = self.inner.write().await;
        let mut stack = vec![id];
        while let Some(current_id) = stack.pop() {
            let Some(cn) = data.nodes.remove(&current_id) else {
                continue;
            };
            if let Some(siblings) = data.children.get_mut(&cn.node.parent_id) {
                siblings.retain(|&nid| nid != current_id);
            }
            let removed_blob_id = cn.node.blob_id;
            data.remove_blob_ref(current_id, removed_blob_id);
            if let Some(blob_id) = removed_blob_id {
                if !data.blob_nodes.contains_key(&blob_id) {
                    data.blobs.remove(&blob_id);
                }
            }
            if let Some(child_ids) = data.children.remove(&Some(current_id)) {
                stack.extend(child_ids);
            }
        }
    }

    pub async fn set_blob_info(&self, blob_id: BlobId, info: BlobInfo) {
        let mut data = self.inner.write().await;
        data.blobs.insert(blob_id, info);
    }

    // ---- enrich ----

    fn enrich_nodes(
        data: &TreeData,
        cache_states: &HashMap<String, CacheState>,
        nodes: &mut [ClientNode],
    ) {
        for node in nodes.iter_mut() {
            Self::enrich_single(data, cache_states, node);
        }
    }

    fn enrich_single(
        data: &TreeData,
        cache_states: &HashMap<String, CacheState>,
        node: &mut ClientNode,
    ) {
        if node.node.node_type == NodeType::Folder {
            node.cover_blob_id = data.compute_cover(node.node.id);
        }

        // content_tier + has_thumbnail 从 BlobCache 推算
        if let Some(blob_id) = node.node.blob_id {
            if let Some(info) = data.blobs.get(&blob_id) {
                node.content_tier = BlobCache::content_tier_in(cache_states, &info.content_hash);
                // 本地有缩略图，或服务端可提供（Pending/Done）
                // 本地有缓存，或 MIME 类型支持（可从服务端获取）
                node.has_thumbnail = BlobCache::has_thumbnail_in(cache_states, &info.content_hash)
                    || mime_supports_thumbnail(&info.mime);
            }
        } else if let Some(cover_id) = node.cover_blob_id {
            if let Some(info) = data.blobs.get(&cover_id) {
                node.has_thumbnail = BlobCache::has_thumbnail_in(cache_states, &info.content_hash)
                    || mime_supports_thumbnail(&info.mime);
            }
        }

        node.effective_pin = Self::compute_effective_pin(data, node.node.id);
        node.pin_satisfied = Self::compute_pin_satisfied(data, cache_states, node);
    }

    fn compute_pin_satisfied(
        data: &TreeData,
        cache_states: &HashMap<String, CacheState>,
        node: &ClientNode,
    ) -> bool {
        let effective = node.effective_pin;
        if effective == CacheTier::None {
            return true;
        }
        if node.node.node_type == NodeType::File {
            return node.content_tier >= effective;
        }
        Self::folder_pin_satisfied(data, cache_states, node.node.id)
    }

    fn folder_pin_satisfied(
        data: &TreeData,
        cache_states: &HashMap<String, CacheState>,
        folder_id: NodeId,
    ) -> bool {
        let Some(child_ids) = data.children.get(&Some(folder_id)) else {
            return true;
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
                let current = cn
                    .node
                    .blob_id
                    .and_then(|bid| data.blobs.get(&bid))
                    .map(|info| BlobCache::content_tier_in(cache_states, &info.content_hash))
                    .unwrap_or(CacheTier::None);
                if current < ep {
                    return false;
                }
            } else if !Self::folder_pin_satisfied(data, cache_states, cid) {
                return false;
            }
        }
        true
    }
}
