pub mod random_harness;

use std::net::SocketAddr;

use domain::{Node, NodeType, SortOrder};
use tempfile::TempDir;
use tokio::net::TcpListener;

use client::ws::Broadcaster;

/// 集成测试共享环境：包含一个真实服务端和一个客户端
pub struct TestEnv {
    pub server_url: String,
    pub server_pool: sqlx::SqlitePool,
    pub client_pool: sqlx::SqlitePool,
    pub client_cache: client::cache::BlobCache,
    pub client_tree: client::tree::NodeTree,
    pub broadcaster: Broadcaster,
    pub _server_dir: TempDir,
    pub _client_dir: TempDir,
}

/// 创建独立的客户端实例（共享同一服务端）
pub struct ClientEnv {
    pub pool: sqlx::SqlitePool,
    pub cache: client::cache::BlobCache,
    pub tree: client::tree::NodeTree,
    pub broadcaster: Broadcaster,
    pub _dir: TempDir,
}

pub async fn setup() -> TestEnv {
    let server_dir = tempfile::tempdir().unwrap();
    let client_dir = tempfile::tempdir().unwrap();

    // 服务端 DB + blob store
    let server_db_path = server_dir.path().join("server.db");
    let server_pool = server::db::create_pool(server_db_path.to_str().unwrap())
        .await
        .unwrap();
    server::db::migrate(&server_pool).await.unwrap();

    let blob_root = server_dir.path().join("blobs");
    std::fs::create_dir_all(&blob_root).unwrap();
    let blob_store = server::blob_store::BlobStore::new(blob_root);

    let state = server::AppState {
        db: server_pool.clone(),
        blob_store,
    };

    // 绑定随机端口
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let server_url = format!("http://{addr}");

    let app = server::api::router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // 客户端 DB + cache
    let client_db_path = client_dir.path().join("client.db");
    let client_pool = client::db::create_pool(client_db_path.to_str().unwrap())
        .await
        .unwrap();
    client::db::migrate(&client_pool).await.unwrap();

    let cache = client::cache::BlobCache::new(client_dir.path().join("cache"));
    cache.ensure_dirs().await.unwrap();

    TestEnv {
        server_url,
        server_pool,
        client_pool,
        client_cache: cache,
        client_tree: client::tree::NodeTree::new(),
        broadcaster: Broadcaster::new(),
        _server_dir: server_dir,
        _client_dir: client_dir,
    }
}

/// 创建额外的客户端实例，连接到同一个服务端
pub async fn create_client() -> ClientEnv {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let pool = client::db::create_pool(db_path.to_str().unwrap())
        .await
        .unwrap();
    client::db::migrate(&pool).await.unwrap();
    let cache = client::cache::BlobCache::new(dir.path().join("cache"));
    cache.ensure_dirs().await.unwrap();
    ClientEnv {
        pool,
        cache,
        tree: client::tree::NodeTree::new(),
        broadcaster: Broadcaster::new(),
        _dir: dir,
    }
}

/// 在服务端创建文件夹
pub async fn create_server_folder(
    pool: &sqlx::SqlitePool,
    name: &str,
    parent_id: Option<domain::NodeId>,
) -> Node {
    let now = chrono::Utc::now();
    let node = Node {
        id: domain::NodeId::new(),
        parent_id,
        name: name.to_string(),
        node_type: NodeType::Folder,
        blob_id: None,
        sort_order: SortOrder::default(),
        remark: None,
        tags: vec![],
        rating: None,
        version: 1,
        deleted: false,
        created_at: now,
        updated_at: now,
    };
    server::db::nodes::insert(pool, &node).await.unwrap();
    node
}

/// 在客户端本地创建文件夹（LocalOnly 状态 + pending op）
pub async fn create_client_folder(
    pool: &sqlx::SqlitePool,
    name: &str,
    parent_id: Option<domain::NodeId>,
) -> Node {
    let now = chrono::Utc::now();
    let node = Node {
        id: domain::NodeId::new(),
        parent_id,
        name: name.to_string(),
        node_type: NodeType::Folder,
        blob_id: None,
        sort_order: SortOrder::default(),
        remark: None,
        tags: vec![],
        rating: None,
        version: 1,
        deleted: false,
        created_at: now,
        updated_at: now,
    };
    client::db::nodes::insert(pool, &node, domain::SyncStatus::LocalOnly)
        .await
        .unwrap();
    client::db::ops::add(
        pool,
        &node.id.to_string(),
        0,
        &serde_json::to_string(&node).unwrap(),
        None,
    )
    .await
    .unwrap();
    node
}
