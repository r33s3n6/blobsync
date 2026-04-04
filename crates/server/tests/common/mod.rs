use std::path::PathBuf;

use axum::Router;
use tempfile::TempDir;

pub struct ServerApiEnv {
    pub app: Router,
    pub pool: sqlx::SqlitePool,
    pub blob_store: server::blob_store::BlobStore,
    pub blob_root: PathBuf,
    pub _dir: TempDir,
}

pub async fn setup_api() -> ServerApiEnv {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("server.db");
    let pool = server::db::create_pool(db_path.to_str().unwrap())
        .await
        .unwrap();
    server::db::migrate(&pool).await.unwrap();

    let blob_root = dir.path().join("blobs");
    tokio::fs::create_dir_all(&blob_root).await.unwrap();
    let blob_store = server::blob_store::BlobStore::new(&blob_root);

    let state = server::AppState {
        db: pool.clone(),
        blob_store: blob_store.clone(),
    };

    ServerApiEnv {
        app: server::api::router(state),
        pool,
        blob_store,
        blob_root,
        _dir: dir,
    }
}