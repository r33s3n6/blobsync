use std::collections::{HashMap, HashSet};

use super::{ClientEnv, TestEnv, create_client, setup};
use domain::{BlobFact, BlobId, Node, NodeId, NodeType, ServerBlob, SortOrder, SyncStatus, VariantStatus};
use rand::prelude::*;

#[derive(Debug, Clone)]
pub enum Op {
    ClientCreateFolder { client_idx: usize },
    ClientImportFile { client_idx: usize },
    ClientUpdateRating { client_idx: usize },
    ClientRename { client_idx: usize },
    ClientDelete { client_idx: usize },
    ServerCreateFolder,
    ServerUploadFile,
    ServerUpdateRating,
    ServerDelete,
}

pub struct Client {
    pub env: ClientEnv,
}

pub struct TestHarness {
    pub server_url: String,
    pub server_pool: sqlx::SqlitePool,
    pub clients: Vec<Client>,
    pub _env: TestEnv,
    pub rng: StdRng,
    pub round: usize,
}

impl TestHarness {
    pub async fn new(seed: u64) -> Self {
        let env = setup().await;
        let server_url = env.server_url.clone();
        let server_pool = env.server_pool.clone();

        let c0 = create_client().await;
        let c1 = create_client().await;

        client::sync::bootstrap(&c0.pool, &c0.cache, &c0.tree, &server_url, &c0.broadcaster)
            .await
            .unwrap();
        client::sync::bootstrap(&c1.pool, &c1.cache, &c1.tree, &server_url, &c1.broadcaster)
            .await
            .unwrap();

        TestHarness {
            server_url,
            server_pool,
            clients: vec![Client { env: c0 }, Client { env: c1 }],
            _env: env,
            rng: StdRng::seed_from_u64(seed),
            round: 0,
        }
    }

    pub async fn client_create_folder(&mut self, client_idx: usize) {
        let c = &self.clients[client_idx].env;
        let active = client::db::nodes::list_all(&c.pool).await.unwrap();
        let folders: Vec<_> = active
            .iter()
            .filter(|n| {
                n.node.node_type == NodeType::Folder && n.sync_status != SyncStatus::ConflictLocal
            })
            .collect();

        let parent_id = if folders.is_empty() || self.rng.gen_bool(0.3) {
            None
        } else {
            Some(folders[self.rng.gen_range(0..folders.len())].node.id)
        };

        let name = format!(
            "rf_{}_c{}_{}",
            self.round,
            client_idx,
            self.rng.gen_range(0..u16::MAX)
        );
        let now = chrono::Utc::now();
        let node = Node {
            id: NodeId::new(),
            parent_id,
            name,
            node_type: NodeType::Folder,
            blob_id: None,
            sort_order: SortOrder::default(),
            remark: None,
            tags: vec![],
            rating: None,
            version: 1,
            deleted: false,
            created_at: now,
            updated_at: now,
        };
        client::db::nodes::insert(&c.pool, &node, domain::SyncStatus::LocalOnly)
            .await
            .unwrap();
        client::pending::enqueue_create(&c.pool, &node)
            .await
            .unwrap();
    }

    pub async fn client_import_file(&mut self, client_idx: usize) {
        let c = &self.clients[client_idx].env;
        let import_dir = tempfile::tempdir().unwrap();
        let name = format!(
            "file_{}_c{}_{}.txt",
            self.round,
            client_idx,
            self.rng.gen_range(0..u16::MAX)
        );
        std::fs::write(
            import_dir.path().join(&name),
            format!("content_{}", self.rng.gen_range(0..u64::MAX)).as_bytes(),
        )
        .unwrap();

        let active = client::db::nodes::list_all(&c.pool).await.unwrap();
        let folders: Vec<_> = active
            .iter()
            .filter(|n| {
                n.node.node_type == NodeType::Folder && n.sync_status != SyncStatus::ConflictLocal
            })
            .collect();
        let parent_id = if folders.is_empty() || self.rng.gen_bool(0.3) {
            None
        } else {
            Some(folders[self.rng.gen_range(0..folders.len())].node.id)
        };

        client::import::import_directory(
            &c.pool,
            &c.cache,
            &c.tree,
            &c.broadcaster,
            import_dir.path(),
            parent_id,
        )
        .await
        .unwrap();
    }

    pub async fn client_update_rating(&mut self, client_idx: usize) {
        let c = &self.clients[client_idx].env;
        let active: Vec<_> = client::db::nodes::list_all(&c.pool)
            .await
            .unwrap()
            .into_iter()
            .filter(|n| n.sync_status != SyncStatus::ConflictLocal)
            .collect();
        if active.is_empty() {
            return;
        }
        let target = &active[self.rng.gen_range(0..active.len())];
        let rating = if self.rng.gen_bool(0.3) {
            None
        } else {
            Some(self.rng.gen_range(1..=5))
        };
        let upd = client::db::nodes::NodeUpdate {
            name: None,
            remark: None,
            tags: None,
            rating: Some(rating),
            sort_order: None,
        };
        if let Some(updated) =
            client::db::nodes::update_metadata(&c.pool, target.node.id, &upd, true)
                .await
                .unwrap()
        {
            let _ = updated;
            client::pending::enqueue_update(&c.pool, target.node.id, &upd, target.node.version)
                .await
                .unwrap();
        }
    }

    pub async fn client_rename(&mut self, client_idx: usize) {
        let c = &self.clients[client_idx].env;
        let active: Vec<_> = client::db::nodes::list_all(&c.pool)
            .await
            .unwrap()
            .into_iter()
            .filter(|n| n.sync_status != SyncStatus::ConflictLocal)
            .collect();
        if active.is_empty() {
            return;
        }
        let target = &active[self.rng.gen_range(0..active.len())];
        let new_name = format!("rn_{}_{}", self.round, self.rng.gen_range(0..u16::MAX));
        let upd = client::db::nodes::NodeUpdate {
            name: Some(new_name),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        };
        if let Some(updated) =
            client::db::nodes::update_metadata(&c.pool, target.node.id, &upd, true)
                .await
                .unwrap()
        {
            let _ = updated;
            client::pending::enqueue_update(&c.pool, target.node.id, &upd, target.node.version)
                .await
                .unwrap();
        }
    }

    pub async fn client_delete(&mut self, client_idx: usize) {
        let c = &self.clients[client_idx].env;
        let active: Vec<_> = client::db::nodes::list_all(&c.pool)
            .await
            .unwrap()
            .into_iter()
            .filter(|n| n.sync_status != SyncStatus::ConflictLocal)
            .collect();
        if active.is_empty() {
            return;
        }
        let target = &active[self.rng.gen_range(0..active.len())];
        client::db::nodes::soft_delete(&c.pool, target.node.id)
            .await
            .unwrap();
        client::pending::enqueue_delete(&c.pool, target.node.id, target.node.version)
            .await
            .unwrap();
    }

    /// 服务端直接写入带 blob 的文件节点，模拟服务端上传场景
    pub async fn server_upload_file(&mut self) {
        let blob_store =
            server::blob_store::BlobStore::new(self._env._server_dir.path().join("blobs"));

        let content = format!("srv_file_{}_{}", self.round, self.rng.next_u64()).into_bytes();
        let (hash, _) = blob_store.store(&content).await.unwrap();

        let blob = ServerBlob {
            fact: BlobFact {
                id: BlobId::new(),
                content_hash: hash,
                size_bytes: content.len() as i64,
                mime: "text/plain".to_string(),
                ext: "txt".to_string(),
                created_at: chrono::Utc::now(),
            },
            thumbnail_status: VariantStatus::None,
            resampled_status: VariantStatus::None,
        };
        server::db::blobs::insert(&self.server_pool, &blob)
            .await
            .unwrap();

        let active = server::db::nodes::list_all_active(&self.server_pool)
            .await
            .unwrap();
        let folders: Vec<_> = active
            .iter()
            .filter(|n| n.node_type == NodeType::Folder)
            .collect();

        let parent_id = if folders.is_empty() || self.rng.gen_bool(0.3) {
            None
        } else {
            Some(folders[self.rng.gen_range(0..folders.len())].id)
        };

        let name = format!(
            "srvfile_{}_{}_{}.txt",
            self.round,
            self.rng.gen_range(0..u16::MAX),
            &blob.content_hash[..8]
        );
        let now = chrono::Utc::now();
        let node = Node {
            id: NodeId::new(),
            parent_id,
            name,
            node_type: NodeType::File,
            blob_id: Some(blob.id),
            sort_order: SortOrder::default(),
            remark: None,
            tags: vec![],
            rating: None,
            version: 1,
            deleted: false,
            created_at: now,
            updated_at: now,
        };
        server::db::nodes::insert(&self.server_pool, &node)
            .await
            .unwrap();
    }

    pub async fn server_create_folder(&mut self) {
        let active = server::db::nodes::list_all_active(&self.server_pool)
            .await
            .unwrap();
        let folders: Vec<_> = active
            .iter()
            .filter(|n| n.node_type == NodeType::Folder)
            .collect();

        let parent_id = if folders.is_empty() || self.rng.gen_bool(0.3) {
            None
        } else {
            Some(folders[self.rng.gen_range(0..folders.len())].id)
        };

        let name = format!("sf_{}_{}", self.round, self.rng.gen_range(0..u16::MAX));
        let now = chrono::Utc::now();
        let node = Node {
            id: NodeId::new(),
            parent_id,
            name,
            node_type: NodeType::Folder,
            blob_id: None,
            sort_order: SortOrder::default(),
            remark: None,
            tags: vec![],
            rating: None,
            version: 1,
            deleted: false,
            created_at: now,
            updated_at: now,
        };
        server::db::nodes::insert(&self.server_pool, &node)
            .await
            .unwrap();
    }

    pub async fn server_update_rating(&mut self) {
        let active = server::db::nodes::list_all_active(&self.server_pool)
            .await
            .unwrap();
        if active.is_empty() {
            return;
        }
        let target = &active[self.rng.gen_range(0..active.len())];
        let rating = if self.rng.gen_bool(0.3) {
            None
        } else {
            Some(self.rng.gen_range(1..=5) as i32)
        };
        server::db::nodes::update_metadata(
            &self.server_pool,
            target.id,
            &server::db::nodes::NodeUpdate {
                name: None,
                remark: None,
                tags: None,
                rating: Some(rating),
                sort_order: None,
            },
        )
        .await
        .unwrap();
    }

    pub async fn server_delete(&mut self) {
        let active = server::db::nodes::list_all_active(&self.server_pool)
            .await
            .unwrap();
        if active.is_empty() {
            return;
        }
        let target = &active[self.rng.gen_range(0..active.len())];
        server::db::nodes::soft_delete(&self.server_pool, target.id)
            .await
            .unwrap();
    }

    pub fn generate_ops(&mut self, count: usize) -> Vec<Op> {
        let choices: Vec<(Op, u32)> = vec![
            (Op::ClientCreateFolder { client_idx: 0 }, 15),
            (Op::ClientCreateFolder { client_idx: 1 }, 15),
            (Op::ClientImportFile { client_idx: 0 }, 10),
            (Op::ClientImportFile { client_idx: 1 }, 10),
            (Op::ClientUpdateRating { client_idx: 0 }, 10),
            (Op::ClientUpdateRating { client_idx: 1 }, 10),
            (Op::ClientRename { client_idx: 0 }, 5),
            (Op::ClientRename { client_idx: 1 }, 5),
            (Op::ClientDelete { client_idx: 0 }, 5),
            (Op::ClientDelete { client_idx: 1 }, 5),
            (Op::ServerCreateFolder, 15),
            (Op::ServerUploadFile, 10),
            (Op::ServerUpdateRating, 5),
            (Op::ServerDelete, 3),
        ];

        let total_weight: u32 = choices.iter().map(|(_, w)| w).sum();
        let mut ops = Vec::with_capacity(count);

        for _ in 0..count {
            let mut r = self.rng.gen_range(0..total_weight);
            for (op, weight) in &choices {
                if r < *weight {
                    ops.push(op.clone());
                    break;
                }
                r -= weight;
            }
        }
        ops
    }

    pub async fn execute_op(&mut self, op: &Op) {
        match op {
            Op::ClientCreateFolder { client_idx } => self.client_create_folder(*client_idx).await,
            Op::ClientImportFile { client_idx } => self.client_import_file(*client_idx).await,
            Op::ClientUpdateRating { client_idx } => self.client_update_rating(*client_idx).await,
            Op::ClientRename { client_idx } => self.client_rename(*client_idx).await,
            Op::ClientDelete { client_idx } => self.client_delete(*client_idx).await,
            Op::ServerCreateFolder => self.server_create_folder().await,
            Op::ServerUploadFile => self.server_upload_file().await,
            Op::ServerUpdateRating => self.server_update_rating().await,
            Op::ServerDelete => self.server_delete().await,
        }
    }

    pub async fn sync_all(&self) {
        for c in &self.clients {
            client::sync::full_sync(
                &c.env.pool,
                &c.env.cache,
                &c.env.tree,
                &self.server_url,
                &c.env.broadcaster,
            )
            .await
            .unwrap();
        }
    }

    pub async fn snapshot_client(&self, idx: usize) -> Vec<NodeSnapshot> {
        let all = client::db::nodes::list_all(&self.clients[idx].env.pool)
            .await
            .unwrap();
        let mut snaps: Vec<NodeSnapshot> = all
            .into_iter()
            .filter(|cn| cn.sync_status == SyncStatus::Synced)
            .map(|cn| NodeSnapshot {
                id: cn.node.id,
                parent_id: cn.node.parent_id,
                name: cn.node.name,
                rating: cn.node.rating,
                blob_id: cn.node.blob_id,
            })
            .collect();
        snaps.sort_by_key(|s| s.id.to_string());
        snaps
    }

    pub async fn snapshot_server(&self) -> Vec<NodeSnapshot> {
        let all = server::db::nodes::list_all_active(&self.server_pool)
            .await
            .unwrap();
        let mut snaps: Vec<NodeSnapshot> = all
            .into_iter()
            .map(|n| NodeSnapshot {
                id: n.id,
                parent_id: n.parent_id,
                name: n.name,
                rating: n.rating,
                blob_id: n.blob_id,
            })
            .collect();
        snaps.sort_by_key(|s| s.id.to_string());
        snaps
    }

    /// 验证每个客户端所有文件节点的 blob 元数据完整性
    pub async fn verify_blobs_complete(&self) {
        for (i, c) in self.clients.iter().enumerate() {
            let all = client::db::nodes::list_all(&c.env.pool).await.unwrap();
            for cn in &all {
                if let Some(blob_id) = cn.node.blob_id {
                    let blob = client::db::blobs::find_by_id(&c.env.pool, blob_id)
                        .await
                        .unwrap();
                    assert!(
                        blob.is_some(),
                        "客户端 {i} 节点 '{}' (blob_id={}) 缺少 blob 元数据",
                        cn.node.name,
                        blob_id.0
                    );
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSnapshot {
    pub id: NodeId,
    pub parent_id: Option<NodeId>,
    pub name: String,
    pub rating: Option<i32>,
    pub blob_id: Option<BlobId>,
}

/// 比较两个快照，返回差异描述（空 = 一致）
pub fn diff_snapshots(
    label_a: &str,
    a: &[NodeSnapshot],
    label_b: &str,
    b: &[NodeSnapshot],
) -> Vec<String> {
    let mut diffs = Vec::new();
    let map_a: HashMap<NodeId, &NodeSnapshot> = a.iter().map(|s| (s.id, s)).collect();
    let map_b: HashMap<NodeId, &NodeSnapshot> = b.iter().map(|s| (s.id, s)).collect();

    let all_ids: HashSet<NodeId> = map_a.keys().chain(map_b.keys()).copied().collect();

    for id in all_ids {
        match (map_a.get(&id), map_b.get(&id)) {
            (Some(sa), Some(sb)) => {
                if sa.name != sb.name {
                    diffs.push(format!(
                        "节点 {} name 不一致: {label_a}={:?} vs {label_b}={:?}",
                        id, sa.name, sb.name
                    ));
                }
                if sa.parent_id != sb.parent_id {
                    diffs.push(format!(
                        "节点 {} parent_id 不一致: {label_a}={:?} vs {label_b}={:?}",
                        id, sa.parent_id, sb.parent_id
                    ));
                }
                if sa.blob_id != sb.blob_id {
                    diffs.push(format!(
                        "节点 {} blob_id 不一致: {label_a}={:?} vs {label_b}={:?}",
                        id, sa.blob_id, sb.blob_id
                    ));
                }
                if sa.rating != sb.rating {
                    diffs.push(format!(
                        "节点 {} rating 不一致: {label_a}={:?} vs {label_b}={:?}",
                        id, sa.rating, sb.rating
                    ));
                }
            }
            (Some(sa), None) => {
                diffs.push(format!("节点 {} ({:?}) 仅在 {label_a} 存在", id, sa.name));
            }
            (None, Some(sb)) => {
                diffs.push(format!("节点 {} ({:?}) 仅在 {label_b} 存在", id, sb.name));
            }
            (None, None) => unreachable!(),
        }
    }

    diffs
}
