mod blobs;
mod bootstrap;
mod import;
mod nodes;
mod sync_push;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post};
use axum::Router;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

use crate::AppState;

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/nodes/roots", get(nodes::list_roots))
        .route("/nodes/{id}", get(nodes::get_node))
        .route("/nodes/{id}/children", get(nodes::list_children))
        .route("/nodes", post(nodes::create_node))
        .route("/nodes/{id}", patch(nodes::update_node))
        .route("/nodes/{id}/move", post(nodes::move_node))
        .route("/nodes/{id}", delete(nodes::delete_node))
        .route("/search", get(nodes::search))
        // 上传接口需要接收大文件，禁用 axum 默认 2MB 限制
        .route(
            "/upload",
            post(blobs::upload).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/blobs/{id}",
            get(blobs::download)
                .put(blobs::put_blob_with_id)
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/blobs/{id}/thumbnail", get(blobs::thumbnail))
        .route("/blobs/{id}/resampled", get(blobs::resampled))
        .route("/bootstrap/tree", get(bootstrap::bootstrap_tree))
        .route("/sync/changes", get(bootstrap::changes_since))
        .route("/sync/push", post(sync_push::push_operations))
        .route("/import", post(import::import));

    Router::new()
        .nest("/api", api)
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
