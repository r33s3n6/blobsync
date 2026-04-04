use axum::Json;
use axum::extract::State;

use crate::AppState;
use crate::error::{AppError, AppResult};
use crate::pin_download;
use crate::sync;

pub async fn trigger_sync(State(state): State<AppState>) -> AppResult<Json<sync::SyncSummary>> {
    let server_url = state
        .server_url
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("未配置 SERVER_URL".into()))?;

    let mut summary = sync::full_sync(
        &state.db,
        &state.cache,
        &state.tree,
        server_url,
        &state.broadcaster,
    )
    .await?;

    // 同步后触发 pin 下载
    let pool = state.db.clone();
    let cache = state.cache.clone();
    let tree = state.tree.clone();
    let url = server_url.to_string();
    let pin_state = state.pin_state.clone();
    let broadcaster = state.broadcaster.clone();
    tokio::spawn(async move {
        pin_download::trigger_pin_download(&pool, &cache, &tree, &url, &pin_state, &broadcaster)
            .await;
    });

    summary.pin_downloads_pending = state.pin_state.pending_count();
    summary.pin_downloading = state.pin_state.is_active();

    Ok(Json(summary))
}

pub async fn sync_status(State(state): State<AppState>) -> AppResult<Json<sync::SyncSummary>> {
    let mut summary = sync::status(&state.db, state.server_url.as_deref()).await?;
    summary.pin_downloads_pending = state.pin_state.pending_count();
    summary.pin_downloading = state.pin_state.is_active();
    Ok(Json(summary))
}
