mod blobs;
mod nodes;
mod sync_api;
mod ws_handler;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

use crate::AppState;

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        // 节点
        .route("/nodes/roots", get(nodes::list_roots))
        .route("/nodes/{id}", get(nodes::get_node))
        .route("/nodes/{id}/children", get(nodes::list_children))
        .route("/nodes", post(nodes::create_node))
        .route("/nodes/{id}", patch(nodes::update_node))
        .route("/nodes/{id}/move", post(nodes::move_node))
        .route("/nodes/{id}", delete(nodes::delete_node))
        .route("/nodes/{id}/pin-level", patch(nodes::set_pin_level))
        // 搜索和标签
        .route("/search", get(nodes::search))
        .route("/tags", get(nodes::list_tags))
        // blob
        .route("/blobs/{id}", get(blobs::download))
        .route("/blobs/{id}/thumbnail", get(blobs::thumbnail))
        .route("/blobs/{id}/resampled", get(blobs::resampled))
        // 导入
        .route("/import", post(nodes::import_dir))
        // 同步
        .route("/sync/trigger", post(sync_api::trigger_sync))
        .route("/sync/status", get(sync_api::sync_status))
        // WebSocket
        .route("/ws", get(ws_handler::ws_upgrade));

    Router::new()
        .nest("/api", api)
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
