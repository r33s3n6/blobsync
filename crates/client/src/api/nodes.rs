use std::path::PathBuf;

use axum::Json;
use axum::extract::{Path, Query, State};
use domain::{CacheTier, Node, NodeId, NodeType, SortOrder, SyncStatus};
use serde::Deserialize;

use crate::AppState;
use crate::db;
use crate::db::nodes::{ClientNode, NodeUpdate, SearchFilter};
use crate::error::{AppError, AppResult};
use crate::ws::WsEvent;

/// 自定义反序列化：区分字段缺失（None）、字段值为 null（Some(None)）、字段有值（Some(Some(x))）
/// 配合 #[serde(default)] 使用，解决 serde 默认行为下无法清空 nullable 字段的问题
fn deser_opt_opt<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    serde::Deserialize::deserialize(de).map(Some)
}

pub async fn list_roots(State(state): State<AppState>) -> AppResult<Json<Vec<ClientNode>>> {
    let nodes = state.tree.list_roots(&state.cache);
    Ok(Json(nodes))
}

pub async fn get_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<ClientNode>> {
    let node = state
        .tree
        .get_by_id(id, &state.cache)
        .ok_or(AppError::NotFound)?;
    Ok(Json(node))
}

pub async fn list_children(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<Vec<ClientNode>>> {
    let parent = state
        .tree
        .get_by_id(id, &state.cache)
        .ok_or(AppError::NotFound)?;
    let sort = parent.node.sort_order;
    let children = state.tree.list_children(id, sort, &state.cache);
    Ok(Json(children))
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
) -> AppResult<Json<ClientNode>> {
    if let Some(pid) = req.parent_id {
        let parent = state
            .tree
            .get_by_id(pid, &state.cache)
            .ok_or(AppError::NotFound)?;
        if parent.node.node_type == NodeType::File {
            return Err(AppError::BadRequest("不能在文件下创建子节点".into()));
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

    db::nodes::insert(&state.db, &node, SyncStatus::LocalOnly).await?;
    db::ops::add(
        &state.db,
        &node.id.to_string(),
        0,
        &serde_json::to_string(&node)?,
        None,
    )
    .await?;

    let created = db::nodes::get_by_id(&state.db, node.id)
        .await?
        .ok_or(AppError::Internal(anyhow::anyhow!("刚创建的节点找不到")))?;
    state.tree.upsert(created.clone());

    state.broadcaster.send(WsEvent::NodesChanged {
        node_ids: vec![node.id.to_string()],
    });

    Ok(Json(created))
}

#[derive(Deserialize)]
pub struct UpdateNodeRequest {
    pub name: Option<String>,
    // 使用 deser_opt_opt 以区分字段缺失（不改）、null（清空）、有值（设置）
    #[serde(default, deserialize_with = "deser_opt_opt")]
    pub remark: Option<Option<String>>,
    pub tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deser_opt_opt")]
    pub rating: Option<Option<i32>>,
    pub sort_order: Option<SortOrder>,
}

pub async fn update_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(req): Json<UpdateNodeRequest>,
) -> AppResult<Json<ClientNode>> {
    let upd = NodeUpdate {
        name: req.name,
        remark: req.remark,
        tags: req.tags,
        rating: req.rating,
        sort_order: req.sort_order,
    };
    let node = db::nodes::update_metadata(&state.db, id, &upd, true)
        .await?
        .ok_or(AppError::NotFound)?;

    db::ops::add(
        &state.db,
        &id.to_string(),
        1,
        &serde_json::to_string(&node.node)?,
        Some(node.node.version - 1),
    )
    .await?;

    state.tree.upsert(node.clone());
    let enriched = state.tree.get_by_id(id, &state.cache).unwrap_or(node);

    state.broadcaster.send(WsEvent::NodesChanged {
        node_ids: vec![id.to_string()],
    });

    Ok(Json(enriched))
}

#[derive(Deserialize)]
pub struct MoveRequest {
    pub new_parent_id: Option<NodeId>,
}

pub async fn move_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(req): Json<MoveRequest>,
) -> AppResult<Json<()>> {
    if req.new_parent_id == Some(id) {
        return Err(AppError::BadRequest("不能移动到自身".into()));
    }
    db::nodes::move_node(&state.db, id, req.new_parent_id).await?;

    db::ops::add(
        &state.db,
        &id.to_string(),
        3,
        &serde_json::to_string(&serde_json::json!({ "new_parent_id": req.new_parent_id }))?,
        None,
    )
    .await?;

    if let Ok(Some(updated)) = db::nodes::get_by_id(&state.db, id).await {
        state.tree.upsert(updated);
    }

    state.broadcaster.send(WsEvent::NodesChanged {
        node_ids: vec![id.to_string()],
    });

    Ok(Json(()))
}

pub async fn delete_node(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
) -> AppResult<Json<serde_json::Value>> {
    let affected = db::nodes::soft_delete(&state.db, id).await?;
    db::ops::add(&state.db, &id.to_string(), 2, "{}", None).await?;
    state.tree.remove(id);

    state.broadcaster.send(WsEvent::NodesChanged {
        node_ids: vec![id.to_string()],
    });

    Ok(Json(serde_json::json!({ "deleted": affected })))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
    pub min_rating: Option<i32>,
    pub has_rating: Option<bool>,
    pub tags: Option<String>,
}

pub async fn search(
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> AppResult<Json<Vec<ClientNode>>> {
    if q.min_rating.is_some() || q.has_rating.is_some() || q.tags.is_some() {
        let filter = SearchFilter {
            q: q.q,
            min_rating: q.min_rating,
            has_rating: q.has_rating,
            tags: q
                .tags
                .map(|t| t.split(',').map(|s| s.trim().to_string()).collect())
                .unwrap_or_default(),
        };
        let results = db::nodes::search(&state.db, &filter).await?;
        return Ok(Json(results));
    }

    let results = state
        .tree
        .search(q.q.as_deref().unwrap_or(""), &state.cache);
    Ok(Json(results))
}

pub async fn list_tags(State(state): State<AppState>) -> AppResult<Json<Vec<String>>> {
    let tags = db::nodes::list_all_tags(&state.db).await?;
    Ok(Json(tags))
}

#[derive(Deserialize)]
pub struct ImportRequest {
    pub source_path: String,
    pub parent_id: Option<NodeId>,
}

pub async fn import_dir(
    State(state): State<AppState>,
    Json(req): Json<ImportRequest>,
) -> AppResult<Json<serde_json::Value>> {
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

    Ok(Json(serde_json::json!({ "imported": nodes.len() })))
}

#[derive(Deserialize)]
pub struct PinLevelRequest {
    pub pin_level: CacheTier,
}

pub async fn set_pin_level(
    State(state): State<AppState>,
    Path(id): Path<NodeId>,
    Json(req): Json<PinLevelRequest>,
) -> AppResult<Json<()>> {
    db::nodes::set_pin_level(&state.db, id, req.pin_level).await?;
    if let Ok(Some(updated)) = db::nodes::get_by_id(&state.db, id).await {
        state.tree.upsert(updated);
    }
    // 触发后台 pin 下载
    if let Some(ref url) = state.server_url {
        let pool = state.db.clone();
        let cache = state.cache.clone();
        let tree = state.tree.clone();
        let url = url.clone();
        let pin_state = state.pin_state.clone();
        let broadcaster = state.broadcaster.clone();
        tokio::spawn(async move {
            crate::pin_download::trigger_pin_download(
                &pool,
                &cache,
                &tree,
                &url,
                &pin_state,
                &broadcaster,
            )
            .await;
        });
    }

    state.broadcaster.send(WsEvent::NodesChanged {
        node_ids: vec![id.to_string()],
    });

    Ok(Json(()))
}
