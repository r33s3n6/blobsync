use std::path::Path;

use axum::extract::State;
use axum::Json;
use chrono::Utc;
use domain::{Blob, BlobId, Node, NodeId, NodeType, SortOrder};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::blob_store::variants;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::AppState;

#[derive(Deserialize)]
pub struct ImportRequest {
    /// 服务端本地文件系统路径
    pub source_path: String,
    /// 导入到哪个父节点下，null 则作为根节点
    pub parent_id: Option<NodeId>,
}

#[derive(Serialize)]
pub struct ImportResult {
    pub root_node_id: NodeId,
    pub folders_created: u64,
    pub files_created: u64,
    pub bytes_total: u64,
}

pub async fn import(
    State(state): State<AppState>,
    Json(req): Json<ImportRequest>,
) -> AppResult<Json<ImportResult>> {
    let source = Path::new(&req.source_path);

    if !source.is_absolute() {
        return Err(AppError::BadRequest("source_path must be absolute".into()));
    }
    // 检查源路径是否为目录并且存在
    let meta = tokio::fs::metadata(source)
        .await
        .map_err(|e| AppError::BadRequest(format!("cannot access source_path: {e}")))?;
    if !meta.is_dir() {
        return Err(AppError::BadRequest(
            "source_path is not a directory".into(),
        ));
    }

    // 如果指定了 parent_id，确认存在且是文件夹
    if let Some(pid) = req.parent_id {
        let parent = db::nodes::get_by_id(&state.db, pid)
            .await?
            .ok_or(AppError::BadRequest("parent not found".into()))?;
        if parent.node_type != NodeType::Folder {
            return Err(AppError::BadRequest("parent is not a folder".into()));
        }
    }

    let result = do_import(&state, source, req.parent_id).await?;
    Ok(Json(result))
}

/// 遍历目录树，创建节点和 blob
async fn do_import(
    state: &AppState,
    source: &Path,
    parent_id: Option<NodeId>,
) -> anyhow::Result<ImportResult> {
    use std::collections::HashMap;

    let mut folders_created: u64 = 0;
    let mut files_created: u64 = 0;
    let mut bytes_total: u64 = 0;

    // 目录路径 → NodeId 的映射，用于维护树结构
    let mut dir_map: HashMap<std::path::PathBuf, NodeId> = HashMap::new();

    // 根文件夹
    let root_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("imported")
        .to_string();
    let root_id = NodeId::new();
    let now = Utc::now();

    let root_node = Node {
        id: root_id,
        parent_id,
        name: root_name,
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
    db::nodes::insert(&state.db, &root_node).await?;
    dir_map.insert(source.to_path_buf(), root_id);
    folders_created += 1;

    // walkdir 是同步的，在 blocking 线程中收集条目
    let source_owned = source.to_path_buf();
    let entries: Vec<walkdir::DirEntry> = tokio::task::spawn_blocking(move || {
        WalkDir::new(&source_owned)
            .min_depth(1)
            .sort_by_file_name()
            .into_iter()
            .filter_map(|e| e.ok())
            .collect()
    })
    .await?;

    for entry in entries {
        let path = entry.path().to_path_buf();
        let entry_parent = match path.parent() {
            Some(p) => p.to_path_buf(),
            None => continue,
        };

        let node_parent_id = dir_map.get(&entry_parent).copied();
        if node_parent_id.is_none() {
            continue; // 父目录不在映射中，跳过
        }

        let name = entry.file_name().to_str().unwrap_or("unnamed").to_string();

        if entry.file_type().is_dir() {
            let folder_id = NodeId::new();
            let node = Node {
                id: folder_id,
                parent_id: node_parent_id,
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
            db::nodes::insert(&state.db, &node).await?;
            dir_map.insert(path, folder_id);
            folders_created += 1;
        } else if entry.file_type().is_file() {
            let data = match tokio::fs::read(&path).await {
                Ok(d) => d,
                Err(e) => {
                    tracing::warn!("skip unreadable file {}: {e}", path.display());
                    continue;
                }
            };

            let size = data.len() as i64;
            bytes_total += size as u64;

            let (content_hash, storage_key) = state.blob_store.store(&data).await?;

            let blob_id = match db::blobs::find_by_hash(&state.db, &content_hash).await? {
                Some(existing) => existing.id,
                None => {
                    let mime = mime_guess::from_path(&path)
                        .first_or_octet_stream()
                        .to_string();
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_lowercase();
                    let new_blob_id = BlobId::new();
                    let blob = Blob {
                        id: new_blob_id,
                        content_hash: content_hash.clone(),
                        size_bytes: size,
                        mime: mime.clone(),
                        ext,
                        created_at: now,
                    };
                    db::blobs::insert(&state.db, &blob).await?;

                    // 为图片/视频生成变体（key 由 content_hash 推导，无需写回 DB）
                    if mime.starts_with("image/") {
                        let data_c = data.clone();
                        let (thumb, resamp) = tokio::task::spawn_blocking(move || {
                            (
                                variants::generate_thumbnail(&data_c).ok().flatten(),
                                variants::generate_resampled(&data_c).ok().flatten(),
                            )
                        })
                        .await?;
                        let h = &content_hash;
                        if let Some(ref d) = thumb {
                            let tk = format!("_thumb/{}/{}/{}.webp", &h[..2], &h[2..4], h);
                            state.blob_store.store_with_key(&tk, d).await?;
                        }
                        if let Some(ref d) = resamp {
                            let rk = format!("_resampled/{}/{}/{}.webp", &h[..2], &h[2..4], h);
                            state.blob_store.store_with_key(&rk, d).await?;
                        }
                    } else if mime.starts_with("video/") {
                        let video_path = state.blob_store.root().join(&storage_key);
                        if let Some(thumb_data) =
                            variants::generate_video_thumbnail(&video_path).await?
                        {
                            let h = &content_hash;
                            let tk = format!("_thumb/{}/{}/{}.webp", &h[..2], &h[2..4], h);
                            state.blob_store.store_with_key(&tk, &thumb_data).await?;
                        }
                    }

                    new_blob_id
                }
            };

            let node = Node {
                id: NodeId::new(),
                parent_id: node_parent_id,
                name,
                node_type: NodeType::File,
                blob_id: Some(blob_id),
                sort_order: SortOrder::default(),
                remark: None,
                tags: vec![],
                rating: None,
                version: 1,
                deleted: false,
                created_at: now,
                updated_at: now,
            };
            db::nodes::insert(&state.db, &node).await?;
            files_created += 1;
        }
    }

    Ok(ImportResult {
        root_node_id: root_id,
        folders_created,
        files_created,
        bytes_total,
    })
}
