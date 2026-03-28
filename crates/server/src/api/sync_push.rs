use axum::extract::State;
use axum::Json;
use domain::{Node, NodeId};
use serde::{Deserialize, Serialize};

use crate::db;
use crate::error::AppResult;
use crate::AppState;

/// 客户端推送的单个操作
#[derive(Debug, Deserialize)]
pub struct PushOp {
    pub op_id: String,
    pub entity_id: String,
    /// 0=create, 1=update, 2=delete, 3=move
    pub op_type: i32,
    pub payload: serde_json::Value,
    pub base_version: Option<i64>,
}

/// 单个操作的处理结果
#[derive(Debug, Serialize)]
pub struct PushResult {
    pub op_id: String,
    pub ok: bool,
    /// 冲突时返回服务端当前版本
    pub conflict_version: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PushRequest {
    pub ops: Vec<PushOp>,
}

#[derive(Debug, Serialize)]
pub struct PushResponse {
    pub results: Vec<PushResult>,
}

/// 处理客户端推送的操作列表
pub async fn push_operations(
    State(state): State<AppState>,
    Json(req): Json<PushRequest>,
) -> AppResult<Json<PushResponse>> {
    let mut results = Vec::with_capacity(req.ops.len());

    for op in req.ops {
        let result = apply_op(&state, &op).await;
        match result {
            Ok(r) => results.push(r),
            Err(e) => results.push(PushResult {
                op_id: op.op_id,
                ok: false,
                conflict_version: None,
                error: Some(format!("{e:#}")),
            }),
        }
    }

    Ok(Json(PushResponse { results }))
}

async fn apply_op(state: &AppState, op: &PushOp) -> anyhow::Result<PushResult> {
    let node_id: NodeId = op
        .entity_id
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid entity_id"))?;

    match op.op_type {
        0 => apply_create(state, &op.op_id, node_id, &op.payload).await,
        1 => apply_update(state, &op.op_id, node_id, &op.payload, op.base_version).await,
        2 => apply_delete(state, &op.op_id, node_id).await,
        3 => apply_move(state, &op.op_id, node_id, &op.payload).await,
        _ => Ok(PushResult {
            op_id: op.op_id.clone(),
            ok: false,
            conflict_version: None,
            error: Some("unknown op_type".into()),
        }),
    }
}

async fn apply_create(
    state: &AppState,
    op_id: &str,
    node_id: NodeId,
    payload: &serde_json::Value,
) -> anyhow::Result<PushResult> {
    // 检查是否已存在（幂等）
    if db::nodes::get_by_id(&state.db, node_id).await?.is_some() {
        return Ok(PushResult {
            op_id: op_id.to_string(),
            ok: true,
            conflict_version: None,
            error: None,
        });
    }

    let node: Node =
        serde_json::from_value(payload.clone()).map_err(|e| anyhow::anyhow!("bad payload: {e}"))?;
    db::nodes::insert(&state.db, &node).await?;

    Ok(PushResult {
        op_id: op_id.to_string(),
        ok: true,
        conflict_version: None,
        error: None,
    })
}

async fn apply_update(
    state: &AppState,
    op_id: &str,
    node_id: NodeId,
    payload: &serde_json::Value,
    base_version: Option<i64>,
) -> anyhow::Result<PushResult> {
    let current = match db::nodes::get_by_id(&state.db, node_id).await? {
        Some(n) => n,
        None => {
            return Ok(PushResult {
                op_id: op_id.to_string(),
                ok: false,
                conflict_version: None,
                error: Some("node not found".into()),
            })
        }
    };

    // 版本冲突检测
    if let Some(base) = base_version {
        if current.version != base {
            return Ok(PushResult {
                op_id: op_id.to_string(),
                ok: false,
                conflict_version: Some(current.version),
                error: Some("version conflict".into()),
            });
        }
    }

    let update: db::nodes::NodeUpdate = serde_json::from_value(payload.clone())
        .map_err(|e| anyhow::anyhow!("bad update payload: {e}"))?;
    db::nodes::update_metadata(&state.db, node_id, &update).await?;

    Ok(PushResult {
        op_id: op_id.to_string(),
        ok: true,
        conflict_version: None,
        error: None,
    })
}

async fn apply_delete(
    state: &AppState,
    op_id: &str,
    node_id: NodeId,
) -> anyhow::Result<PushResult> {
    db::nodes::soft_delete(&state.db, node_id).await?;
    Ok(PushResult {
        op_id: op_id.to_string(),
        ok: true,
        conflict_version: None,
        error: None,
    })
}

async fn apply_move(
    state: &AppState,
    op_id: &str,
    node_id: NodeId,
    payload: &serde_json::Value,
) -> anyhow::Result<PushResult> {
    let new_parent: Option<NodeId> = payload
        .get("new_parent_id")
        .and_then(|v| v.as_str())
        .map(|s| s.parse())
        .transpose()
        .map_err(|_| anyhow::anyhow!("bad new_parent_id"))?;

    db::nodes::move_node(&state.db, node_id, new_parent).await?;

    Ok(PushResult {
        op_id: op_id.to_string(),
        ok: true,
        conflict_version: None,
        error: None,
    })
}
