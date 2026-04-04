pub mod api;
pub mod blob_store;
pub mod db;
pub mod error;
pub mod variants;

#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::SqlitePool,
    pub blob_store: blob_store::BlobStore,
}
