use axum::Json;
use axum::extract::{Path, Query, State};
use domain::{NodeId, NodeMetadataPatch};

use crate::AppState;
use crate::db::nodes::ClientNode;
use crate::error::AppResult;
use crate::services::nodes as node_service;
use crate::services::nodes::{
    CreateNodeInput, ImportDirectoryInput, MoveNodeInput, SearchNodesInput, SetPinLevelInput,
};

pub async fn list_roots(State(state): State<AppState>) -> AppResult<Json<Vec<ClientNode>>> {
    Ok(Json(node_service::list_roots(&state).await?))
}

pub async fn get_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<ClientNode>> {
    Ok(Json(node_service::get_node(&state, id).await?))
}

pub async fn list_children(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<Vec<ClientNode>>> {
    Ok(Json(node_service::list_children(&state, id).await?))
}

pub async fn create_node(
    State(state): State<AppState>,
    Json(req): Json<CreateNodeInput>,
) -> AppResult<Json<ClientNode>> {
    Ok(Json(node_service::create_node(&state, req).await?))
}

pub async fn update_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(req): Json<NodeMetadataPatch>,
) -> AppResult<Json<ClientNode>> {
    Ok(Json(node_service::update_node(&state, id, req).await?))
}

pub async fn move_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(req): Json<MoveNodeInput>,
) -> AppResult<Json<()>> {
    node_service::move_node(&state, id, req).await?;
    Ok(Json(()))
}

pub async fn delete_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<serde_json::Value>> {
    let affected = node_service::delete_node(&state, id).await?;
    Ok(Json(serde_json::json!({ "deleted": affected })))
}

pub async fn search(
    State(state): State<AppState>,
    Query(q): Query<SearchNodesInput>,
) -> AppResult<Json<Vec<ClientNode>>> {
    Ok(Json(node_service::search(&state, q).await?))
}

pub async fn list_tags(State(state): State<AppState>) -> AppResult<Json<Vec<String>>> {
    Ok(Json(node_service::list_tags(&state).await?))
}

pub async fn import_dir(
    State(state): State<AppState>,
    Json(req): Json<ImportDirectoryInput>,
) -> AppResult<Json<serde_json::Value>> {
    let imported = node_service::import_directory(&state, req).await?;
    Ok(Json(serde_json::json!({ "imported": imported })))
}

pub async fn set_pin_level(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(req): Json<SetPinLevelInput>,
) -> AppResult<Json<()>> {
    node_service::set_pin_level(&state, id, req).await?;
    Ok(Json(()))
}
