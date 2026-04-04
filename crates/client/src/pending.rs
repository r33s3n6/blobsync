use domain::{
    MoveNodePayload, Node, NodeChangeKind, NodeId, NodeMetadataPatch, PushOperation,
    PushOperationPayload,
};
use sqlx::SqlitePool;

use crate::db;
use domain::SyncStatus;

pub async fn enqueue_create(pool: &SqlitePool, node: &Node) -> anyhow::Result<()> {
    db::ops::add(
        pool,
        &node.id.to_string(),
        NodeChangeKind::Create,
        &serde_json::to_string(&PushOperationPayload::Create(node.clone()))?,
        None,
        None,
    )
    .await
}

pub async fn enqueue_update(
    pool: &SqlitePool,
    node_id: NodeId,
    patch: &NodeMetadataPatch,
    base_version: i64,
) -> anyhow::Result<()> {
    db::ops::add(
        pool,
        &node_id.to_string(),
        NodeChangeKind::Update,
        &serde_json::to_string(&PushOperationPayload::UpdateMetadata(patch.clone()))?,
        Some(base_version),
        None,
    )
    .await
}

async fn current_sync_seq(pool: &SqlitePool) -> anyhow::Result<Option<i64>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT value FROM sync_state WHERE key = 'sync_seq'")
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(value,)| value.parse::<i64>().ok()))
}

pub async fn enqueue_delete(
    pool: &SqlitePool,
    node_id: NodeId,
    base_version: i64,
) -> anyhow::Result<()> {
    let subtree = db::nodes::list_subtree_including_deleted(pool, node_id).await?;
    let subtree_ids: Vec<NodeId> = subtree.into_iter().map(|entry| entry.node.id).collect();
    if !subtree_ids.is_empty() {
        db::ops::delete_pending_for_entities(pool, &subtree_ids).await?;
    }

    db::ops::add(
        pool,
        &node_id.to_string(),
        NodeChangeKind::Delete,
        &serde_json::to_string(&PushOperationPayload::Delete)?,
        Some(base_version),
        current_sync_seq(pool).await?,
    )
    .await
}

pub async fn enqueue_move(
    pool: &SqlitePool,
    node_id: NodeId,
    new_parent_id: Option<NodeId>,
    base_version: i64,
) -> anyhow::Result<()> {
    db::ops::add(
        pool,
        &node_id.to_string(),
        NodeChangeKind::Move,
        &serde_json::to_string(&PushOperationPayload::Move(MoveNodePayload {
            new_parent_id,
        }))?,
        Some(base_version),
        current_sync_seq(pool).await?,
    )
    .await
}

pub fn to_push_operation(op: &db::ops::PendingOp) -> anyhow::Result<PushOperation> {
    let node_id: NodeId = op.entity_id.parse()?;
    let payload: PushOperationPayload = serde_json::from_str(&op.payload)
        .map_err(|e| anyhow::anyhow!("解析 pending op payload 失败 {}: {e}", op.op_id))?;
    if payload.kind() != op.op_type {
        anyhow::bail!(
            "pending op kind 与 payload 不一致 op_id={} kind={:?}",
            op.op_id,
            op.op_type
        );
    }
    Ok(PushOperation {
        op_id: op.op_id.clone(),
        node_id,
        base_version: op.base_version,
        base_seq: op.base_seq,
        payload,
    })
}

pub async fn prune_resolved(pool: &SqlitePool) -> anyhow::Result<u64> {
    let pending = db::ops::list_pending(pool).await?;
    let mut resolved = 0u64;

    for op in pending {
        let Ok(node_id) = op.entity_id.parse::<NodeId>() else {
            continue;
        };

        let should_clear = match db::nodes::get_by_id(pool, node_id).await? {
            None => true,
            Some(node) => node.sync_status == SyncStatus::Synced,
        };

        if should_clear {
            db::ops::mark_done(pool, &op.op_id).await?;
            resolved += 1;
        }
    }

    if resolved > 0 {
        db::ops::cleanup_done(pool).await?;
    }

    Ok(resolved)
}
