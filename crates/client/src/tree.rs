use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use domain::{
    BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, mime_supports_thumbnail, sort_nodes,
};

use crate::cache::BlobCache;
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
}

impl TreeData {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            children: HashMap::new(),
            blobs: HashMap::new(),
        }
    }

    fn rebuild_children_index(&mut self) {
        self.children.clear();
        for (id, cn) in &self.nodes {
            self.children
                .entry(cn.node.parent_id)
                .or_default()
                .push(*id);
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

impl NodeTree {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(TreeData::new())),
        }
    }

    /// 从已加载的节点列表和 blob 信息构建树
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

    // ---- 读操作 ----

    pub fn list_roots(&self, cache: &BlobCache) -> Vec<ClientNode> {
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
        Self::enrich_nodes(&data, cache, &mut result);
        result
    }

    pub fn list_children(
        &self,
        parent_id: NodeId,
        sort: SortOrder,
        cache: &BlobCache,
    ) -> Vec<ClientNode> {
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

        Self::enrich_nodes(&data, cache, &mut result);
        result
    }

    pub fn get_by_id(&self, id: NodeId, cache: &BlobCache) -> Option<ClientNode> {
        let data = self.inner.read().unwrap();
        let mut node = data.nodes.get(&id)?.clone();
        Self::enrich_single(&data, cache, &mut node);
        Some(node)
    }

    /// 搜索（文本匹配，简单场景走内存）
    pub fn search(&self, q: &str, cache: &BlobCache) -> Vec<ClientNode> {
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
        Self::enrich_nodes(&data, cache, &mut result);
        result
    }

    pub fn get_blob_info(&self, blob_id: BlobId) -> Option<BlobInfo> {
        let data = self.inner.read().unwrap();
        data.blobs.get(&blob_id).cloned()
    }

    pub fn effective_pin_level(&self, id: NodeId) -> CacheTier {
        let data = self.inner.read().unwrap();
        Self::compute_effective_pin(&data, id)
    }

    /// pin 不满足的文件：effective_pin > content_tier
    pub fn list_pin_unsatisfied(
        &self,
        cache: &BlobCache,
    ) -> Vec<(NodeId, BlobId, CacheTier, CacheTier)> {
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
            let current = data
                .blobs
                .get(&blob_id)
                .map(|info| cache.content_tier(&info.content_hash))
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

    pub fn upsert(&self, cn: ClientNode) {
        let mut data = self.inner.write().unwrap();
        let id = cn.node.id;
        let parent_id = cn.node.parent_id;

        if let Some(old) = data.nodes.get(&id) {
            if old.node.parent_id != parent_id {
                let old_parent = old.node.parent_id;
                if let Some(siblings) = data.children.get_mut(&old_parent) {
                    siblings.retain(|&nid| nid != id);
                }
                data.children.entry(parent_id).or_default().push(id);
            }
        } else {
            data.children.entry(parent_id).or_default().push(id);
        }

        data.nodes.insert(id, cn);
    }

    pub fn remove(&self, id: NodeId) {
        let mut data = self.inner.write().unwrap();
        if let Some(cn) = data.nodes.remove(&id) {
            if let Some(siblings) = data.children.get_mut(&cn.node.parent_id) {
                siblings.retain(|&nid| nid != id);
            }
            if let Some(child_ids) = data.children.remove(&Some(id)) {
                for cid in child_ids {
                    data.nodes.remove(&cid);
                }
            }
        }
    }

    pub fn set_blob_info(&self, blob_id: BlobId, info: BlobInfo) {
        let mut data = self.inner.write().unwrap();
        data.blobs.insert(blob_id, info);
    }

    /// 查找引用指定 blob 的节点
    pub fn find_nodes_by_blob(&self, blob_id: BlobId) -> Vec<NodeId> {
        let data = self.inner.read().unwrap();
        data.nodes
            .iter()
            .filter(|(_, cn)| cn.node.blob_id == Some(blob_id))
            .map(|(id, _)| *id)
            .collect()
    }

    // ---- enrich ----

    fn enrich_nodes(data: &TreeData, cache: &BlobCache, nodes: &mut [ClientNode]) {
        for node in nodes.iter_mut() {
            Self::enrich_single(data, cache, node);
        }
    }

    fn enrich_single(data: &TreeData, cache: &BlobCache, node: &mut ClientNode) {
        if node.node.node_type == NodeType::Folder {
            node.cover_blob_id = data.compute_cover(node.node.id);
        }

        // content_tier + has_thumbnail 从 BlobCache 推算
        if let Some(blob_id) = node.node.blob_id {
            if let Some(info) = data.blobs.get(&blob_id) {
                node.content_tier = cache.content_tier(&info.content_hash);
                // 本地有缩略图，或服务端可提供（Pending/Done）
                // 本地有缓存，或 MIME 类型支持（可从服务端获取）
                node.has_thumbnail =
                    cache.has_thumbnail(&info.content_hash) || mime_supports_thumbnail(&info.mime);
            }
        } else if let Some(cover_id) = node.cover_blob_id {
            if let Some(info) = data.blobs.get(&cover_id) {
                node.has_thumbnail =
                    cache.has_thumbnail(&info.content_hash) || mime_supports_thumbnail(&info.mime);
            }
        }

        node.effective_pin = Self::compute_effective_pin(data, node.node.id);
        node.pin_satisfied = Self::compute_pin_satisfied(data, cache, node);
    }

    fn compute_pin_satisfied(data: &TreeData, cache: &BlobCache, node: &ClientNode) -> bool {
        let effective = node.effective_pin;
        if effective == CacheTier::None {
            return true;
        }
        if node.node.node_type == NodeType::File {
            return node.content_tier >= effective;
        }
        Self::folder_pin_satisfied(data, cache, node.node.id)
    }

    fn folder_pin_satisfied(data: &TreeData, cache: &BlobCache, folder_id: NodeId) -> bool {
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
                    .map(|info| cache.content_tier(&info.content_hash))
                    .unwrap_or(CacheTier::None);
                if current < ep {
                    return false;
                }
            } else if !Self::folder_pin_satisfied(data, cache, cid) {
                return false;
            }
        }
        true
    }
}
