use std::path::PathBuf;

use domain::{CacheTier, Node, NodeId, NodeMetadataPatch, NodeType, SortOrder, SyncStatus};
use serde::Deserialize;

use crate::AppState;
use crate::db;
use crate::db::nodes::{ClientNode, SearchFilter};
use crate::error::{AppError, AppResult};
use crate::pending;
use crate::pin_download;
use crate::tree::MoveValidation;
use crate::ws::WsEvent;

#[derive(Deserialize)]
pub struct CreateNodeInput {
    pub parent_id: Option<NodeId>,
    pub name: String,
    pub node_type: NodeType,
}

#[derive(Deserialize)]
pub struct MoveNodeInput {
    pub new_parent_id: Option<NodeId>,
}

#[derive(Deserialize)]
pub struct SearchNodesInput {
    pub q: Option<String>,
    pub min_rating: Option<i32>,
    pub has_rating: Option<bool>,
    pub tags: Option<String>,
}

#[derive(Deserialize)]
pub struct ImportDirectoryInput {
    pub source_path: String,
    pub parent_id: Option<NodeId>,
}

#[derive(Deserialize)]
pub struct SetPinLevelInput {
    pub pin_level: CacheTier,
}

pub async fn list_roots(state: &AppState) -> AppResult<Vec<ClientNode>> {
    Ok(state.tree.list_roots(&state.cache).await)
}

pub async fn get_node(state: &AppState, id: NodeId) -> AppResult<ClientNode> {
    state
        .tree
        .get_by_id(id, &state.cache)
        .await
        .ok_or(AppError::NotFound)
}

pub async fn list_children(state: &AppState, id: NodeId) -> AppResult<Vec<ClientNode>> {
    state
        .tree
        .list_children_for_parent(id, &state.cache)
        .await
        .ok_or(AppError::NotFound)
}

pub async fn create_node(state: &AppState, req: CreateNodeInput) -> AppResult<ClientNode> {
    let mut sync_status = SyncStatus::LocalOnly;
    if let Some(parent_id) = req.parent_id {
        let parent = state
            .tree
            .get_node_snapshot(parent_id)
            .await
            .ok_or(AppError::NotFound)?;
        if parent.node.node_type == NodeType::File {
            return Err(AppError::BadRequest("不能在文件下创建子节点".into()));
        }
        if parent.sync_status == SyncStatus::ConflictLocal {
            sync_status = SyncStatus::ConflictLocal;
        }
    }

    let now = chrono::Utc::now();
    let node = Node {
        id: NodeId::new(),
        parent_id: req.parent_id,
        name: req.name,
        node_type: req.node_type,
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

    db::nodes::insert(&state.db, &node, sync_status).await?;
    if req.node_type == NodeType::Folder {
        db::nodes::set_pin_level(&state.db, node.id, CacheTier::Full).await?;
    }
    if sync_status != SyncStatus::ConflictLocal {
        pending::enqueue_create(&state.db, &node).await?;
    }

    let created = db::nodes::get_by_id(&state.db, node.id)
        .await?
        .ok_or(AppError::Internal(anyhow::anyhow!("刚创建的节点找不到")))?;
    state.tree.upsert(created.clone()).await;
    notify_nodes_changed(state, &[node.id]);

    Ok(created)
}

pub async fn update_node(
    state: &AppState,
    id: NodeId,
    req: NodeMetadataPatch,
) -> AppResult<ClientNode> {
    let current = db::nodes::get_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let should_sync = current.sync_status != SyncStatus::ConflictLocal;

    let node = db::nodes::update_metadata(&state.db, id, &req, should_sync)
        .await?
        .ok_or(AppError::NotFound)?;

    if should_sync {
        pending::enqueue_update(&state.db, id, &req, node.node.version - 1).await?;
    }

    state.tree.upsert(node.clone()).await;
    let enriched = state.tree.get_by_id(id, &state.cache).await.unwrap_or(node);
    notify_nodes_changed(state, &[id]);

    Ok(enriched)
}

pub async fn move_node(state: &AppState, id: NodeId, req: MoveNodeInput) -> AppResult<()> {
    match state.tree.validate_move_target(id, req.new_parent_id).await {
        MoveValidation::Valid => {}
        MoveValidation::NodeMissing | MoveValidation::ParentMissing => {
            return Err(AppError::NotFound);
        }
        MoveValidation::SelfTarget => {
            return Err(AppError::BadRequest("不能移动到自身".into()));
        }
        MoveValidation::ParentIsFile => {
            return Err(AppError::BadRequest("不能移动到文件下".into()));
        }
        MoveValidation::DescendantTarget => {
            return Err(AppError::BadRequest("不能移动到后代目录下".into()));
        }
    }

    let current = db::nodes::get_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;
    db::nodes::move_node(&state.db, id, req.new_parent_id).await?;

    if current.sync_status != SyncStatus::ConflictLocal {
        pending::enqueue_move(&state.db, id, req.new_parent_id, current.node.version).await?;
    }

    if let Some(updated) = db::nodes::get_by_id(&state.db, id).await? {
        state.tree.upsert(updated).await;
    }

    notify_nodes_changed(state, &[id]);
    Ok(())
}

pub async fn delete_node(state: &AppState, id: NodeId) -> AppResult<u64> {
    let existing = db::nodes::get_by_id(&state.db, id).await?;
    if let Some(node) = existing.as_ref() {
        if node.sync_status == SyncStatus::LocalOnly {
            let subtree = db::nodes::list_subtree_including_deleted(&state.db, id).await?;
            let pure_local_only = !subtree.is_empty()
                && subtree
                    .iter()
                    .all(|entry| entry.sync_status == SyncStatus::LocalOnly);

            if pure_local_only {
                let deleted = db::nodes::hard_delete_subtree(&state.db, id).await?;
                db::ops::delete_pending_for_entities(&state.db, &deleted.node_ids).await?;
                for blob_id in deleted.blob_ids {
                    db::blobs::delete_if_unreferenced(&state.db, blob_id).await?;
                }
                state.tree.remove(id).await;
                notify_nodes_changed(state, &[id]);
                return Ok(deleted.affected);
            }
        }
    }

    let affected = db::nodes::soft_delete(&state.db, id).await?;
    if let Some(node) = existing {
        if node.sync_status != SyncStatus::ConflictLocal {
            pending::enqueue_delete(&state.db, id, node.node.version).await?;
        }
    }
    state.tree.remove(id).await;
    notify_nodes_changed(state, &[id]);
    Ok(affected)
}

pub async fn search(state: &AppState, q: SearchNodesInput) -> AppResult<Vec<ClientNode>> {
    if q.min_rating.is_some() || q.has_rating.is_some() || q.tags.is_some() {
        let filter = SearchFilter {
            q: q.q,
            min_rating: q.min_rating,
            has_rating: q.has_rating,
            tags: q
                .tags
                .map(|tags| tags.split(',').map(|tag| tag.trim().to_string()).collect())
                .unwrap_or_default(),
        };
        return Ok(db::nodes::search(&state.db, &filter).await?);
    }

    Ok(state
        .tree
        .search(q.q.as_deref().unwrap_or(""), &state.cache)
        .await)
}

pub async fn list_tags(state: &AppState) -> AppResult<Vec<String>> {
    Ok(db::nodes::list_all_tags(&state.db).await?)
}

pub async fn import_directory(
    state: &AppState,
    req: ImportDirectoryInput,
) -> AppResult<usize> {
    let path = PathBuf::from(&req.source_path);
    let nodes = crate::import::import_directory(
        &state.db,
        &state.cache,
        &state.tree,
        &state.broadcaster,
        &path,
        req.parent_id,
    )
    .await?;

    Ok(nodes.len())
}

pub async fn set_pin_level(
    state: &AppState,
    id: NodeId,
    req: SetPinLevelInput,
) -> AppResult<()> {
    db::nodes::set_pin_level(&state.db, id, req.pin_level).await?;
    if let Some(updated) = db::nodes::get_by_id(&state.db, id).await? {
        state.tree.upsert(updated).await;
    }
    trigger_pin_download(state);
    notify_nodes_changed(state, &[id]);
    Ok(())
}

fn notify_nodes_changed(state: &AppState, node_ids: &[NodeId]) {
    state.broadcaster.send(WsEvent::NodesChanged {
        node_ids: node_ids.iter().map(ToString::to_string).collect(),
    });
}

fn trigger_pin_download(state: &AppState) {
    let Some(server_url) = state.server_url.clone() else {
        return;
    };

    let pool = state.db.clone();
    let cache = state.cache.clone();
    let tree = state.tree.clone();
    let pin_state = state.pin_state.clone();
    let broadcaster = state.broadcaster.clone();
    tokio::spawn(async move {
        pin_download::trigger_pin_download(
            &pool,
            &cache,
            &tree,
            &server_url,
            &pin_state,
            &broadcaster,
        )
        .await;
    });
}