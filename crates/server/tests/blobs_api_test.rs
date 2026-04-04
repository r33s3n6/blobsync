mod common;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use chrono::Utc;
use domain::{BlobFact, BlobId, ServerBlob, VariantStatus};
use http_body_util::BodyExt;
use tower::ServiceExt;

use common::{setup_api, ServerApiEnv};

async fn call_bytes(
    app: axum::Router,
    req: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}

async fn put_blob(env: &ServerApiEnv, id: BlobId, mime: &str, data: &[u8]) {
    let req = Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/blobs/{id}"))
        .header(header::CONTENT_TYPE, mime)
        .body(Body::from(data.to_vec()))
        .unwrap();
    let (status, _, _) = call_bytes(env.app.clone(), req).await;
    assert_eq!(status, StatusCode::OK);
}

async fn insert_blob_direct(env: &ServerApiEnv, mime: &str, ext: &str, data: &[u8]) -> ServerBlob {
    let (hash, _) = env.blob_store.store(data).await.unwrap();
    let blob = ServerBlob {
        fact: BlobFact {
            id: BlobId::new(),
            content_hash: hash,
            size_bytes: data.len() as i64,
            mime: mime.to_string(),
            ext: ext.to_string(),
            created_at: Utc::now(),
        },
        thumbnail_status: VariantStatus::initial_thumbnail(mime),
        resampled_status: VariantStatus::initial_resampled(mime),
    };
    server::db::blobs::insert(&env.pool, &blob).await.unwrap();
    blob
}

fn make_test_image(width: u32, height: u32, seed: u8) -> Vec<u8> {
    use image::{ImageFormat, RgbImage};

    let img = RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([
            ((x + seed as u32) % 255) as u8,
            ((y + seed as u32) % 255) as u8,
            seed.wrapping_mul(17),
        ])
    });
    let mut buf = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    buf
}

#[tokio::test]
async fn test_resampled_for_non_image_falls_back_to_original_blob() {
    let env = setup_api().await;
    let data = b"plain-text-data";
    let blob = insert_blob_direct(&env, "text/plain", "txt", data).await;

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/blobs/{}/resampled", blob.id))
        .body(Body::empty())
        .unwrap();
    let (status, headers, body) = call_bytes(env.app.clone(), req).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "text/plain");
    assert_eq!(body, data);
}

#[tokio::test]
async fn test_thumbnail_for_non_image_returns_not_found() {
    let env = setup_api().await;
    let blob = insert_blob_direct(&env, "text/plain", "txt", b"plain-text-data").await;

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/blobs/{}/thumbnail", blob.id))
        .body(Body::empty())
        .unwrap();
    let (status, _, _) = call_bytes(env.app.clone(), req).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_thumbnail_request_generates_variant_and_marks_status_done() {
    let env = setup_api().await;
    let blob = insert_blob_direct(&env, "image/png", "png", &make_test_image(320, 240, 3)).await;

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/blobs/{}/thumbnail", blob.id))
        .body(Body::empty())
        .unwrap();
    let (status, headers, body) = call_bytes(env.app.clone(), req).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/webp");
    assert!(!body.is_empty());

    let stored = server::db::blobs::find_by_id(&env.pool, blob.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.thumbnail_status, VariantStatus::Done);
    assert!(env.blob_root.join(blob.thumbnail_key()).exists());
}

#[tokio::test]
async fn test_corrupt_image_thumbnail_returns_not_found_and_keeps_pending_status() {
    let env = setup_api().await;
    let blob_id = BlobId::new();
    put_blob(&env, blob_id, "image/png", b"not-a-real-png").await;

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/blobs/{blob_id}/thumbnail"))
        .body(Body::empty())
        .unwrap();
    let (status, _, _) = call_bytes(env.app.clone(), req).await;

    assert_eq!(status, StatusCode::NOT_FOUND);

    let stored = server::db::blobs::find_by_id(&env.pool, blob_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.thumbnail_status, VariantStatus::Pending);
    assert_eq!(stored.resampled_status, VariantStatus::Pending);
}
