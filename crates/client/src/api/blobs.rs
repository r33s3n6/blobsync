use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use domain::BlobId;

use crate::AppState;
use crate::error::AppResult;
use crate::services::blobs as blob_service;

const CACHE_MAX_AGE: &str = "public, max-age=31536000, immutable";

fn ok_with_mime(payload: blob_service::BinaryPayload) -> AppResult<Response> {
    Ok((
        [
            (header::CONTENT_TYPE, payload.mime.clone()),
            (header::CONTENT_LENGTH, payload.data.len().to_string()),
            (header::CACHE_CONTROL, CACHE_MAX_AGE.to_string()),
        ],
        Body::from(payload.data),
    )
        .into_response())
}

pub async fn download(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<Response> {
    ok_with_mime(blob_service::download(&state, id).await?)
}

pub async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<Response> {
    ok_with_mime(blob_service::thumbnail(&state, id).await?)
}

pub async fn resampled(
    State(state): State<AppState>,
    Path(id): Path<BlobId>,
) -> AppResult<Response> {
    ok_with_mime(blob_service::resampled(&state, id).await?)
}
