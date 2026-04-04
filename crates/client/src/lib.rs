pub mod api;
pub mod cache;
mod conflict;
pub mod db;
pub mod error;
pub mod import;
pub mod pending;
pub mod pin_download;
pub mod services;
pub mod sync;
pub mod tree;
pub mod ws;

use std::path::PathBuf;

/// 客户端全局状态
#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::SqlitePool,
    pub cache: cache::BlobCache,
    pub tree: tree::NodeTree,
    pub server_url: Option<String>,
    pub pin_state: pin_download::PinDownloadState,
    pub broadcaster: ws::Broadcaster,
}

/// 客户端配置
pub struct Config {
    pub data_dir: PathBuf,
    pub server_url: Option<String>,
    pub listen_addr: std::net::SocketAddr,
}

impl Config {
    pub fn from_env() -> Self {
        let data_dir = std::env::var("CLIENT_DATA_DIR")
            .unwrap_or_else(|_| "client-data".into())
            .into();
        let server_url = std::env::var("SERVER_URL").ok();
        let listen_addr = std::env::var("CLIENT_LISTEN_ADDR")
            .unwrap_or_else(|_| "127.0.0.1:3001".into())
            .parse()
            .expect("CLIENT_LISTEN_ADDR 格式无效");
        Self {
            data_dir,
            server_url,
            listen_addr,
        }
    }
}
