use std::path::Path;

use chrono::Utc;
use domain::{Blob, BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, SyncStatus};
use sqlx::SqlitePool;
use walkdir::WalkDir;

use crate::cache::BlobCache;
use crate::db;

/// 导入本地目录到某个父节点下。
/// - 原始文件存入本地缓存，blob 标记 needs_upload=true，等待 push_blobs 同步到服务端
/// - 缩略图/resampled 按需由服务端生成，不在导入时生成（避免阻塞）
/// - 每个创建的节点都加入 pending_ops，以便下次同步时推送到服务端
pub async fn import_directory(
    pool: &SqlitePool,
    cache: &BlobCache,
    source: &Path,
    parent_id: Option<NodeId>,
) -> anyhow::Result<Vec<Node>> {
    if !source.is_dir() {
        anyhow::bail!("源路径不是目录: {}", source.display());
    }

    let mut created = Vec::new();
    // 路径 → 节点 ID 映射，用于维持目录结构
    let mut dir_map = std::collections::HashMap::new();
    dir_map.insert(source.to_path_buf(), parent_id);

    for entry in WalkDir::new(source).min_depth(1).sort_by_file_name() {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        // 跳过隐藏文件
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
                sort_order: SortOrder::NameAsc,
                remark: None,
                tags: vec![],
                rating: None,
                version: 1,
                deleted: false,
                created_at: now,
                updated_at: now,
            };
            db::nodes::insert(pool, &node, SyncStatus::LocalOnly).await?;
            // 顶层导入文件夹设置 pin_level=Full，子节点通过 effective_pin 继承
            let is_top_level = this_parent_id == parent_id;
            if is_top_level {
                db::nodes::set_pin_level(pool, node_id, CacheTier::Full).await?;
            }
            // 加入 pending_ops，等待推送到服务端
            db::ops::add(pool, &node.id.to_string(), 0, &serde_json::to_string(&node)?, None).await?;
            dir_map.insert(path.to_path_buf(), Some(node_id));
            created.push(node);
        } else if entry.file_type().is_file() {
            let data = tokio::fs::read(path).await?;
            if data.is_empty() {
                continue;
            }

            let mime = mime_guess::from_path(path)
                .first_or_octet_stream()
                .to_string();

            // 存储 blob 到本地缓存（原始文件）
            let (hash, _rel_path) = cache.store_blob(&data).await?;

            // 去重：同一 hash 复用已有 blob
            let blob = match db::blobs::find_by_hash(pool, &hash).await? {
                Some(existing) => existing,
                None => {
                    let ext = path
                        .extension()
                        .map(|e| e.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let blob = Blob {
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

            // 缩略图/resampled 不在导入时生成，needs_upload=true 标记待上传到服务端
            db::blobs::mark_needs_upload(pool, blob.id).await?;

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
            db::nodes::insert(pool, &node, SyncStatus::LocalOnly).await?;
            // content_tier 从 blobs.has_original 动态推断，无需手动设置

            // 加入 pending_ops，等待推送到服务端
            db::ops::add(pool, &node.id.to_string(), 0, &serde_json::to_string(&node)?, None).await?;

            created.push(node);
        }
    }

    Ok(created)
}
