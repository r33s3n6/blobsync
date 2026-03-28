use axum::extract::{Query, State};
use axum::Json;
use domain::{Blob, Node};
use serde::{Deserialize, Serialize};

use crate::db;
use crate::error::AppResult;
use crate::AppState;

#[derive(Serialize)]
pub struct BootstrapResponse {
    pub nodes: Vec<Node>,
    pub blobs: Vec<Blob>,
    /// 当前最新 seq，客户端用于后续增量同步
    pub latest_seq: i64,
}

pub async fn bootstrap_tree(State(state): State<AppState>) -> AppResult<Json<BootstrapResponse>> {
    let nodes = db::nodes::list_all_active(&state.db).await?;
    let blobs = db::blobs::list_all(&state.db).await?;
    let latest_seq = db::nodes::latest_seq(&state.db).await?;
    Ok(Json(BootstrapResponse {
        nodes,
        blobs,
        latest_seq,
    }))
}

// ---- 增量同步 ----

#[derive(Deserialize)]
pub struct ChangesQuery {
    pub since: i64,
    pub limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ChangeItem {
    pub seq: i64,
    pub node_id: String,
    pub change_type: i32,
    pub version: i64,
    /// 变更涉及的节点数据（deleted=true 代表 tombstone）
    pub node: Option<Node>,
}

#[derive(Serialize)]
pub struct ChangesResponse {
    pub changes: Vec<ChangeItem>,
    /// 本次返回的最大 seq（用作分页游标）
    pub latest_seq: i64,
    /// 服务端全局最新 seq（用于计算待拉取数）
    pub global_latest_seq: i64,
    /// 是否还有更多
    pub has_more: bool,
    /// 本批次变更中涉及的新 blob 元数据（客户端若无记录需保存）
    pub blobs: Vec<Blob>,
}

/// 增量同步：返回 since_seq 之后的变更
pub async fn changes_since(
    State(state): State<AppState>,
    Query(q): Query<ChangesQuery>,
) -> AppResult<Json<ChangesResponse>> {
    let limit = q.limit.unwrap_or(500).min(2000);
    let entries = db::nodes::changes_since(&state.db, q.since, limit + 1).await?;
    let has_more = entries.len() as i64 > limit;
    let entries: Vec<_> = entries.into_iter().take(limit as usize).collect();

    let mut changes = Vec::with_capacity(entries.len());
    // 收集此批次新出现的 blob_id，随响应返回元数据，避免客户端单独查询
    let mut blob_ids = std::collections::HashSet::new();
    for entry in &entries {
        let node = db::nodes::get_by_id_including_deleted(&state.db, entry.node_id).await?;
        if let Some(ref n) = node {
            if let Some(bid) = n.blob_id {
                blob_ids.insert(bid);
            }
        }
        changes.push(ChangeItem {
            seq: entry.seq,
            node_id: entry.node_id.to_string(),
            change_type: entry.change_type,
            version: entry.version,
            node,
        });
    }

    let mut blobs = Vec::with_capacity(blob_ids.len());
    for bid in blob_ids {
        if let Some(blob) = db::blobs::find_by_id(&state.db, bid).await? {
            blobs.push(blob);
        }
    }

    let latest_seq = entries.last().map(|e| e.seq).unwrap_or(q.since);
    let global_latest_seq = db::nodes::latest_seq(&state.db).await?;

    Ok(Json(ChangesResponse {
        changes,
        latest_seq,
        global_latest_seq,
        has_more,
        blobs,
    }))
}
