use std::collections::HashMap;

use chrono::Utc;
use domain::{
    Node, NodeChangeKind, NodeId, NodeType, PushErrorCode, PushResult, PushResultStatus,
    SortOrder, SyncStatus,
};
use sqlx::SqlitePool;

use crate::db;

#[derive(Debug, Default, Clone, Copy)]
pub struct ConflictResolution {
    pub clear_pending: bool,
    pub force_bootstrap: bool,
}

pub async fn preserve_local_change(
    pool: &SqlitePool,
    op: &db::ops::PendingOp,
    result: &PushResult,
) -> anyhow::Result<ConflictResolution> {
    let node_id: NodeId = op.entity_id.parse()?;

    match op.op_type {
        NodeChangeKind::Update => handle_update_conflict(pool, node_id, result).await,
        NodeChangeKind::Delete => handle_delete_conflict(pool, node_id, result).await,
        NodeChangeKind::Move => handle_move_conflict(pool, node_id, result).await,
        NodeChangeKind::Create => Ok(ConflictResolution::default()),
    }
}

async fn handle_update_conflict(
    pool: &SqlitePool,
    node_id: NodeId,
    result: &PushResult,
) -> anyhow::Result<ConflictResolution> {
    match result.status {
        PushResultStatus::Conflict => {
            copy_metadata_conflict(pool, node_id).await?;
            db::nodes::set_sync_status_including_deleted(pool, node_id, SyncStatus::Synced).await?;
            Ok(ConflictResolution {
                clear_pending: true,
                force_bootstrap: false,
            })
        }
        PushResultStatus::Rejected if result.error_code == Some(PushErrorCode::NodeNotFound) => {
            copy_structural_conflict(pool, node_id).await?;
            db::nodes::set_sync_status_including_deleted(pool, node_id, SyncStatus::Synced).await?;
            Ok(ConflictResolution {
                clear_pending: true,
                force_bootstrap: false,
            })
        }
        _ => Ok(ConflictResolution::default()),
    }
}

async fn handle_delete_conflict(
    pool: &SqlitePool,
    node_id: NodeId,
    result: &PushResult,
) -> anyhow::Result<ConflictResolution> {
    if result.status != PushResultStatus::Conflict {
        return Ok(ConflictResolution::default());
    }

    copy_structural_conflict(pool, node_id).await?;
    db::nodes::mark_subtree_synced_including_deleted(pool, node_id).await?;
    Ok(ConflictResolution {
        clear_pending: true,
        force_bootstrap: true,
    })
}

async fn handle_move_conflict(
    pool: &SqlitePool,
    node_id: NodeId,
    result: &PushResult,
) -> anyhow::Result<ConflictResolution> {
    match result.status {
        PushResultStatus::Conflict => {
            copy_structural_conflict(pool, node_id).await?;
            db::nodes::mark_subtree_synced_including_deleted(pool, node_id).await?;
            Ok(ConflictResolution {
                clear_pending: true,
                force_bootstrap: true,
            })
        }
        PushResultStatus::Rejected => match result.error_code {
            Some(PushErrorCode::ParentNotFound)
            | Some(PushErrorCode::ParentNotFolder)
            | Some(PushErrorCode::WouldCycle) => {
                copy_structural_conflict(pool, node_id).await?;
                db::nodes::mark_subtree_synced_including_deleted(pool, node_id).await?;
                Ok(ConflictResolution {
                    clear_pending: true,
                    force_bootstrap: true,
                })
            }
            Some(PushErrorCode::NodeNotFound) => {
                copy_structural_conflict(pool, node_id).await?;
                db::nodes::set_sync_status_including_deleted(pool, node_id, SyncStatus::Synced)
                    .await?;
                Ok(ConflictResolution {
                    clear_pending: true,
                    force_bootstrap: false,
                })
            }
            _ => Ok(ConflictResolution::default()),
        },
        PushResultStatus::Applied => Ok(ConflictResolution::default()),
    }
}

async fn copy_metadata_conflict(pool: &SqlitePool, node_id: NodeId) -> anyhow::Result<()> {
    let Some(node) = db::nodes::get_by_id_including_deleted(pool, node_id)
        .await?
        .map(|cn| cn.node)
    else {
        return Ok(());
    };

    let target_parent = active_parent_or_none(pool, node.parent_id).await?;
    let name = unique_child_name(pool, target_parent, &node.name).await?;
    let copy = copied_node(&node, target_parent, name);
    db::nodes::insert_conflict_copy(pool, &copy).await
}

async fn copy_structural_conflict(pool: &SqlitePool, node_id: NodeId) -> anyhow::Result<()> {
    let path = local_path_including_deleted(pool, node_id).await?;
    if path.is_empty() {
        return Ok(());
    }

    let conflict_root = ensure_conflict_root(pool).await?;
    let mut parent = Some(conflict_root);
    for ancestor in path.iter().take(path.len().saturating_sub(1)) {
        parent = Some(ensure_local_folder(pool, parent, &ancestor.name).await?);
    }

    clone_subtree_under(pool, node_id, parent).await
}

async fn clone_subtree_under(
    pool: &SqlitePool,
    root_id: NodeId,
    parent_id: Option<NodeId>,
) -> anyhow::Result<()> {
    let subtree = db::nodes::list_subtree_including_deleted(pool, root_id).await?;
    if subtree.is_empty() {
        return Ok(());
    }

    let mut nodes_by_id = HashMap::new();
    let mut children = HashMap::<NodeId, Vec<Node>>::new();
    for cn in subtree {
        let node = cn.node;
        if let Some(pid) = node.parent_id {
            children.entry(pid).or_default().push(node.clone());
        }
        nodes_by_id.insert(node.id, node);
    }

    for child_list in children.values_mut() {
        child_list.sort_by(|left, right| left.name.cmp(&right.name));
    }

    let Some(root) = nodes_by_id.get(&root_id).cloned() else {
        return Ok(());
    };

    let mut stack = vec![(root, parent_id)];
    while let Some((node, new_parent_id)) = stack.pop() {
        let name = unique_child_name(pool, new_parent_id, &node.name).await?;
        let copy = copied_node(&node, new_parent_id, name);
        let copy_id = copy.id;
        db::nodes::insert_conflict_copy(pool, &copy).await?;

        if let Some(mut child_nodes) = children.remove(&node.id) {
            child_nodes.reverse();
            for child in child_nodes {
                stack.push((child, Some(copy_id)));
            }
        }
    }

    Ok(())
}

fn copied_node(source: &Node, parent_id: Option<NodeId>, name: String) -> Node {
    let now = Utc::now();
    Node {
        id: NodeId::new(),
        parent_id,
        name,
        node_type: source.node_type,
        blob_id: source.blob_id,
        sort_order: source.sort_order,
        remark: source.remark.clone(),
        tags: source.tags.clone(),
        rating: source.rating,
        version: 1,
        deleted: false,
        created_at: now,
        updated_at: now,
    }
}

async fn local_path_including_deleted(
    pool: &SqlitePool,
    node_id: NodeId,
) -> anyhow::Result<Vec<Node>> {
    let mut current = Some(node_id);
    let mut path = Vec::new();

    while let Some(id) = current {
        let Some(node) = db::nodes::get_by_id_including_deleted(pool, id)
            .await?
            .map(|cn| cn.node)
        else {
            break;
        };
        current = node.parent_id;
        path.push(node);
    }

    path.reverse();
    Ok(path)
}

async fn active_parent_or_none(
    pool: &SqlitePool,
    parent_id: Option<NodeId>,
) -> anyhow::Result<Option<NodeId>> {
    match parent_id {
        Some(id) if db::nodes::get_by_id(pool, id).await?.is_some() => Ok(Some(id)),
        _ => Ok(None),
    }
}

async fn ensure_conflict_root(pool: &SqlitePool) -> anyhow::Result<NodeId> {
    if let Some(id) =
        find_root_folder_by_name(pool, "conflict", Some(SyncStatus::ConflictLocal)).await?
    {
        return Ok(id);
    }
    if find_root_folder_by_name(pool, "conflict", None).await?.is_none() {
        return create_local_folder(pool, None, "conflict".to_string()).await;
    }
    if let Some(id) = find_root_folder_by_name(
        pool,
        "conflict (local)",
        Some(SyncStatus::ConflictLocal),
    )
    .await?
    {
        return Ok(id);
    }
    if find_root_folder_by_name(pool, "conflict (local)", None)
        .await?
        .is_none()
    {
        return create_local_folder(pool, None, "conflict (local)".to_string()).await;
    }
    create_local_folder(pool, None, unique_root_name(pool, "conflict (local)").await?).await
}

async fn ensure_local_folder(
    pool: &SqlitePool,
    parent_id: Option<NodeId>,
    name: &str,
) -> anyhow::Result<NodeId> {
    if let Some(id) = find_child_folder(pool, parent_id, name).await? {
        return Ok(id);
    }
    create_local_folder(pool, parent_id, name.to_string()).await
}

async fn create_local_folder(
    pool: &SqlitePool,
    parent_id: Option<NodeId>,
    name: String,
) -> anyhow::Result<NodeId> {
    let now = Utc::now();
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
    db::nodes::insert_conflict_copy(pool, &node).await?;
    Ok(node.id)
}

async fn unique_root_name(pool: &SqlitePool, base: &str) -> anyhow::Result<String> {
    unique_child_name(pool, None, base).await
}

async fn unique_child_name(
    pool: &SqlitePool,
    parent_id: Option<NodeId>,
    desired: &str,
) -> anyhow::Result<String> {
    let existing = list_child_names(pool, parent_id).await?;
    if !existing.iter().any(|name| name == desired) {
        return Ok(desired.to_string());
    }

    let conflict_name = format!("{desired} (conflict)");
    if !existing.iter().any(|name| name == &conflict_name) {
        return Ok(conflict_name);
    }

    let mut index = 2;
    loop {
        let candidate = format!("{desired} (conflict {index})");
        if !existing.iter().any(|name| name == &candidate) {
            return Ok(candidate);
        }
        index += 1;
    }
}

async fn list_child_names(
    pool: &SqlitePool,
    parent_id: Option<NodeId>,
) -> anyhow::Result<Vec<String>> {
    let rows: Vec<(String,)> = match parent_id {
        Some(id) => sqlx::query_as("SELECT name FROM nodes WHERE parent_id = ? AND deleted = 0")
            .bind(id.0.as_bytes().as_slice())
            .fetch_all(pool)
            .await?,
        None => sqlx::query_as("SELECT name FROM nodes WHERE parent_id IS NULL AND deleted = 0")
            .fetch_all(pool)
            .await?,
    };
    Ok(rows.into_iter().map(|(name,)| name).collect())
}

async fn find_root_folder_by_name(
    pool: &SqlitePool,
    name: &str,
    required_status: Option<SyncStatus>,
) -> anyhow::Result<Option<NodeId>> {
    let rows: Vec<(Vec<u8>, i32)> = sqlx::query_as(
        "SELECT id, sync_status
         FROM nodes
         WHERE parent_id IS NULL AND deleted = 0 AND node_type = ? AND name = ?
         ORDER BY created_at ASC",
    )
    .bind(NodeType::Folder as i32)
    .bind(name)
    .fetch_all(pool)
    .await?;

    for (id_bytes, sync_status) in rows {
        let status = SyncStatus::from_i32(sync_status);
        if required_status.is_none() || required_status == Some(status) {
            return Ok(Some(NodeId(uuid::Uuid::from_slice(&id_bytes)?)));
        }
    }
    Ok(None)
}

async fn find_child_folder(
    pool: &SqlitePool,
    parent_id: Option<NodeId>,
    name: &str,
) -> anyhow::Result<Option<NodeId>> {
    let row: Option<(Vec<u8>,)> = match parent_id {
        Some(id) => sqlx::query_as(
            "SELECT id FROM nodes
             WHERE parent_id = ? AND deleted = 0 AND node_type = ? AND name = ?
             LIMIT 1",
        )
        .bind(id.0.as_bytes().as_slice())
        .bind(NodeType::Folder as i32)
        .bind(name)
        .fetch_optional(pool)
        .await?,
        None => sqlx::query_as(
            "SELECT id FROM nodes
             WHERE parent_id IS NULL AND deleted = 0 AND node_type = ? AND name = ?
             LIMIT 1",
        )
        .bind(NodeType::Folder as i32)
        .bind(name)
        .fetch_optional(pool)
        .await?,
    };
    row.map(|(id_bytes,)| Ok(NodeId(uuid::Uuid::from_slice(&id_bytes)?)))
        .transpose()
}