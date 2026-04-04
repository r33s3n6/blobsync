use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::Utc;
use domain::{sort_nodes, Node, NodeId, NodeType, SortOrder};
use serde::Deserialize;

use crate::db;
use crate::error::{AppError, AppResult};
use crate::AppState;

pub async fn list_roots(State(state): State<AppState>) -> AppResult<Json<Vec<Node>>> {
    let nodes = db::nodes::list_roots(&state.db).await?;
    Ok(Json(nodes))
}

pub async fn get_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<Node>> {
    let node = db::nodes::get_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(node))
}

pub async fn list_children(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<Vec<Node>>> {
    let parent = db::nodes::get_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound)?;

    let mut nodes = db::nodes::list_children(&state.db, id).await?;
    sort_nodes(&mut nodes, parent.sort_order);
    Ok(Json(nodes))
}

#[derive(Deserialize)]
pub struct CreateNodeRequest {
    pub parent_id: Option<NodeId>,
    pub name: String,
    pub node_type: NodeType,
}

pub async fn create_node(
    State(state): State<AppState>,
    Json(req): Json<CreateNodeRequest>,
) -> AppResult<Json<Node>> {
    if req.name.is_empty() {
        return Err(AppError::BadRequest("name is required".into()));
    }

    if let Some(pid) = req.parent_id {
        let parent = db::nodes::get_by_id(&state.db, pid)
            .await?
            .ok_or(AppError::BadRequest("parent not found".into()))?;
        if parent.node_type != NodeType::Folder {
            return Err(AppError::BadRequest("parent is not a folder".into()));
        }
    }

    let now = Utc::now();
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

    db::nodes::insert(&state.db, &node).await?;
    Ok(Json(node))
}

pub async fn update_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(update): Json<db::nodes::NodeUpdate>,
) -> AppResult<Json<Node>> {
    let node = db::nodes::update_metadata(&state.db, id, &update)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(node))
}

#[derive(Deserialize)]
pub struct MoveRequest {
    pub parent_id: Option<NodeId>,
}

pub async fn move_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(req): Json<MoveRequest>,
) -> AppResult<Json<serde_json::Value>> {
    if req.parent_id == Some(id) {
        return Err(AppError::BadRequest("cannot move into self".into()));
    }

    match db::nodes::move_node(&state.db, id, req.parent_id).await? {
        db::nodes::MoveNodeResult::Moved => Ok(Json(serde_json::json!({ "ok": true }))),
        db::nodes::MoveNodeResult::NotFound => Err(AppError::NotFound),
        db::nodes::MoveNodeResult::ParentNotFound => {
            Err(AppError::BadRequest("parent not found".into()))
        }
        db::nodes::MoveNodeResult::ParentNotFolder => {
            Err(AppError::BadRequest("parent is not a folder".into()))
        }
        db::nodes::MoveNodeResult::WouldCycle => {
            Err(AppError::BadRequest("cannot move into descendant".into()))
        }
    }
}

pub async fn delete_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<serde_json::Value>> {
    let ok = db::nodes::soft_delete(&state.db, id).await?;
    if !ok {
        return Err(AppError::NotFound);
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn search(
    State(state): State<AppState>,
    Query(filter): Query<db::nodes::SearchFilter>,
) -> AppResult<Json<Vec<Node>>> {
    let nodes = db::nodes::search(&state.db, &filter).await?;
    Ok(Json(nodes))
}
