use std::net::SocketAddr;

use server::blob_store::BlobStore;
use server::db;
use server::{api, AppState};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,server=debug".into()),
        )
        .init();

    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "data".into());
    let db_path = std::env::var("DB_PATH").unwrap_or_else(|_| format!("{data_dir}/blobsync.db"));
    let listen_addr: SocketAddr = std::env::var("LISTEN_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:3000".into())
        .parse()?;

    let blob_root = format!("{data_dir}/blobs");
    tokio::fs::create_dir_all(&blob_root).await?;

    let pool = db::create_pool(&db_path).await?;
    db::migrate(&pool).await?;

    let state = AppState {
        db: pool,
        blob_store: BlobStore::new(blob_root),
    };

    let app = api::router(state);

    tracing::info!("listening on {listen_addr}");
    let listener = tokio::net::TcpListener::bind(listen_addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}
