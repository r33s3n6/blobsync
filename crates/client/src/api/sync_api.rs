use axum::Json;
use axum::extract::State;

use crate::AppState;
use crate::error::AppResult;
use crate::services::sync as sync_service;
use crate::sync;

pub async fn trigger_sync(State(state): State<AppState>) -> AppResult<Json<sync::SyncSummary>> {
    Ok(Json(sync_service::trigger_sync(&state).await?))
}

pub async fn sync_status(State(state): State<AppState>) -> AppResult<Json<sync::SyncSummary>> {
    Ok(Json(sync_service::sync_status(&state).await?))
}
