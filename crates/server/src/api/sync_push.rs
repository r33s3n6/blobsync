use axum::extract::State;
use axum::Json;
use domain::{
    MoveNodePayload, Node, NodeMetadataPatch, PushErrorCode, PushOperation, PushOperationPayload,
    PushRequest, PushResponse, PushResult, PushResultStatus,
};

use crate::db;
use crate::error::AppResult;
use crate::AppState;

pub async fn push_operations(
    State(state): State<AppState>,
    Json(req): Json<PushRequest>,
) -> AppResult<Json<PushResponse>> {
    let mut results = Vec::with_capacity(req.ops.len());

    for op in req.ops {
        let result = apply_op(&state, &op).await;
        match result {
            Ok(r) => results.push(r),
            Err(e) => results.push(rejected_result(&op.op_id, None, Some(format!("{e:#}")))),
        }
    }

    Ok(Json(PushResponse { results }))
}

async fn apply_op(state: &AppState, op: &PushOperation) -> anyhow::Result<PushResult> {
    match &op.payload {
        PushOperationPayload::Create(node) => apply_create(state, op, node).await,
        PushOperationPayload::UpdateMetadata(patch) => {
            apply_update(state, op, patch, op.base_version).await
        }
        PushOperationPayload::Delete => apply_delete(state, op).await,
        PushOperationPayload::Move(payload) => apply_move(state, op, payload).await,
    }
}

fn applied_result(op_id: &str) -> PushResult {
    PushResult {
        op_id: op_id.to_string(),
        status: PushResultStatus::Applied,
        conflict_version: None,
        error_code: None,
        error: None,
    }
}

fn conflict_result(op_id: &str, conflict_version: i64) -> PushResult {
    PushResult {
        op_id: op_id.to_string(),
        status: PushResultStatus::Conflict,
        conflict_version: Some(conflict_version),
        error_code: None,
        error: Some("version conflict".into()),
    }
}

fn rejected_result(
    op_id: &str,
    error_code: Option<PushErrorCode>,
    error: Option<String>,
) -> PushResult {
    PushResult {
        op_id: op_id.to_string(),
        status: PushResultStatus::Rejected,
        conflict_version: None,
        error_code,
        error,
    }
}

async fn apply_create(
    state: &AppState,
    op: &PushOperation,
    node: &Node,
) -> anyhow::Result<PushResult> {
    // 幂等
    if db::nodes::get_by_id(&state.db, op.node_id).await?.is_some() {
        return Ok(applied_result(&op.op_id));
    }

    if node.id != op.node_id {
        anyhow::bail!("create payload 的 node_id 与请求不一致");
    }
    db::nodes::insert(&state.db, &node).await?;

    Ok(applied_result(&op.op_id))
}

async fn apply_update(
    state: &AppState,
    op: &PushOperation,
    patch: &NodeMetadataPatch,
    base_version: Option<i64>,
) -> anyhow::Result<PushResult> {
    let current = match db::nodes::get_by_id(&state.db, op.node_id).await? {
        Some(n) => n,
        None => {
            return Ok(rejected_result(
                &op.op_id,
                Some(PushErrorCode::NodeNotFound),
                Some("node not found".into()),
            ));
        }
    };

    if let Some(base) = base_version {
        if current.version != base {
            return Ok(conflict_result(&op.op_id, current.version));
        }
    }

    db::nodes::update_metadata(&state.db, op.node_id, patch).await?;

    Ok(applied_result(&op.op_id))
}

async fn apply_delete(state: &AppState, op: &PushOperation) -> anyhow::Result<PushResult> {
    let current = match db::nodes::get_by_id_including_deleted(&state.db, op.node_id).await? {
        Some(node) => node,
        None => {
            return Ok(rejected_result(
                &op.op_id,
                Some(PushErrorCode::NodeNotFound),
                Some("node not found".into()),
            ));
        }
    };

    if current.deleted {
        return Ok(applied_result(&op.op_id));
    }

    if let Some(base_seq) = op.base_seq {
        if db::nodes::subtree_changed_since(&state.db, op.node_id, base_seq).await? {
            return Ok(conflict_result(&op.op_id, current.version));
        }
    }

    db::nodes::soft_delete(&state.db, op.node_id).await?;
    Ok(applied_result(&op.op_id))
}

async fn apply_move(
    state: &AppState,
    op: &PushOperation,
    payload: &MoveNodePayload,
) -> anyhow::Result<PushResult> {
    let current = match db::nodes::get_by_id(&state.db, op.node_id).await? {
        Some(node) => node,
        None => {
            return Ok(rejected_result(
                &op.op_id,
                Some(PushErrorCode::NodeNotFound),
                Some("node not found".into()),
            ));
        }
    };

    if let Some(base_seq) = op.base_seq {
        if db::nodes::subtree_changed_since(&state.db, op.node_id, base_seq).await? {
            return Ok(conflict_result(&op.op_id, current.version));
        }
    }

    match db::nodes::move_node(&state.db, op.node_id, payload.new_parent_id).await? {
        db::nodes::MoveNodeResult::Moved => Ok(applied_result(&op.op_id)),
        db::nodes::MoveNodeResult::NotFound => Ok(rejected_result(
            &op.op_id,
            Some(PushErrorCode::NodeNotFound),
            Some("node not found".into()),
        )),
        db::nodes::MoveNodeResult::ParentNotFound => Ok(rejected_result(
            &op.op_id,
            Some(PushErrorCode::ParentNotFound),
            Some("parent not found".into()),
        )),
        db::nodes::MoveNodeResult::ParentNotFolder => Ok(rejected_result(
            &op.op_id,
            Some(PushErrorCode::ParentNotFolder),
            Some("parent is not a folder".into()),
        )),
        db::nodes::MoveNodeResult::WouldCycle => Ok(rejected_result(
            &op.op_id,
            Some(PushErrorCode::WouldCycle),
            Some("cannot move into descendant".into()),
        )),
    }
}
