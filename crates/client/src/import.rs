use std::path::Path;

use chrono::Utc;
use domain::{BlobFact, BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, SyncStatus};
use sqlx::SqlitePool;
use walkdir::WalkDir;

use crate::cache::BlobCache;
use crate::db;
use crate::pending;
use crate::tree::{BlobInfo, NodeTree};
use crate::ws::{Broadcaster, WsEvent};

/// 导入本地目录到指定父节点。
/// blob 标记 needs_upload=true，等 push_blobs 上传到服务端。
pub async fn import_directory(
    pool: &SqlitePool,
    cache: &BlobCache,
    tree: &NodeTree,
    broadcaster: &Broadcaster,
    source: &Path,
    parent_id: Option<NodeId>,
) -> anyhow::Result<Vec<Node>> {
    if !source.is_dir() {
        anyhow::bail!("源路径不是目录: {}", source.display());
    }

    let pure_local = match parent_id {
        Some(pid) => db::nodes::get_by_id(pool, pid)
            .await?
            .map(|node| node.sync_status == SyncStatus::ConflictLocal)
            .unwrap_or(false),
        None => false,
    };
    let new_node_status = if pure_local {
        SyncStatus::ConflictLocal
    } else {
        SyncStatus::LocalOnly
    };

    let mut created = Vec::new();
    let mut dir_map = std::collections::HashMap::new();
    dir_map.insert(source.to_path_buf(), parent_id);

    for entry in WalkDir::new(source).min_depth(1).sort_by_file_name() {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        if name.starts_with('.') {
            continue;
        }

        let entry_parent = path.parent().unwrap().to_path_buf();
        let this_parent_id = dir_map.get(&entry_parent).copied().flatten();

        if entry.file_type().is_dir() {
            let node_id = NodeId::new();
            let now = Utc::now();
            let node = Node {
                id: node_id,
                parent_id: this_parent_id,
                name: name.clone(),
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
            db::nodes::insert(pool, &node, new_node_status).await?;
            let is_top_level = this_parent_id == parent_id;
            if is_top_level && new_node_status != SyncStatus::ConflictLocal {
                db::nodes::set_pin_level(pool, node_id, CacheTier::Full).await?;
            }
            if new_node_status != SyncStatus::ConflictLocal {
                pending::enqueue_create(pool, &node).await?;
            }
            dir_map.insert(path.to_path_buf(), Some(node_id));

            // 更新内存树
            if let Ok(Some(cn)) = db::nodes::get_by_id(pool, node_id).await {
                tree.upsert(cn).await;
            }

            created.push(node);
        } else if entry.file_type().is_file() {
            let data = tokio::fs::read(path).await?;
            if data.is_empty() {
                continue;
            }

            let mime = mime_guess::from_path(path)
                .first_or_octet_stream()
                .to_string();

            let (hash, _rel_path) = cache.store_blob(&data).await?;

            let blob = match db::blobs::find_by_hash(pool, &hash).await? {
                Some(existing) => existing,
                None => {
                    let ext = path
                        .extension()
                        .map(|e| e.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let blob = BlobFact {
                        id: BlobId::new(),
                        content_hash: hash.clone(),
                        size_bytes: data.len() as i64,
                        mime: mime.clone(),
                        ext,
                        created_at: Utc::now(),
                    };
                    db::blobs::insert(pool, &blob).await?;
                    blob
                }
            };

            if new_node_status != SyncStatus::ConflictLocal {
                db::blobs::mark_needs_upload(pool, blob.id).await?;
            }

            let node_id = NodeId::new();
            let now = Utc::now();
            let node = Node {
                id: node_id,
                parent_id: this_parent_id,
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
            db::nodes::insert(pool, &node, new_node_status).await?;
            if new_node_status != SyncStatus::ConflictLocal {
                pending::enqueue_create(pool, &node).await?;
            }

            // 更新内存树
            tree.set_blob_info(
                blob.id,
                BlobInfo {
                    content_hash: blob.content_hash.clone(),
                    mime: blob.mime.clone(),
                },
            )
            .await;
            if let Ok(Some(cn)) = db::nodes::get_by_id(pool, node_id).await {
                tree.upsert(cn).await;
            }

            created.push(node);
        }
    }

    // 通知 UI
    let node_ids: Vec<String> = created.iter().map(|n| n.id.to_string()).collect();
    if !node_ids.is_empty() {
        broadcaster.send(WsEvent::NodesChanged { node_ids });
    }

    Ok(created)
}
