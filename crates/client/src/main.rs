use client::{AppState, Config, api, cache, db, pin_download, tree, ws};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,client=debug".into()),
        )
        .init();

    let config = Config::from_env();

    tokio::fs::create_dir_all(&config.data_dir).await?;

    let db_path = config.data_dir.join("client.db");
    let pool = db::create_pool(db_path.to_str().unwrap()).await?;
    db::migrate(&pool).await?;

    let blob_cache = cache::BlobCache::new(config.data_dir.join("cache"));
    blob_cache.ensure_dirs().await?;

    // 启动时扫描文件系统，构建本地缓存状态
    blob_cache.scan().await;

    // 从数据库加载内存树
    let node_tree = tree::NodeTree::new();
    let all_nodes = db::nodes::list_all(&pool).await.unwrap_or_default();
    let blob_infos = db::blobs::list_all_for_tree(&pool)
        .await
        .unwrap_or_default();
    node_tree.load(all_nodes, blob_infos).await;
    tracing::info!("内存树加载完成");

    let pin_state = pin_download::PinDownloadState::new();
    let broadcaster = ws::Broadcaster::new();

    let state = AppState {
        db: pool.clone(),
        cache: blob_cache.clone(),
        tree: node_tree.clone(),
        server_url: config.server_url.clone(),
        pin_state: pin_state.clone(),
        broadcaster: broadcaster.clone(),
    };

    // 启动后台 pin 下载循环
    pin_download::spawn_pin_download_loop(
        pool,
        blob_cache,
        node_tree,
        config.server_url.clone(),
        pin_state,
        broadcaster,
    );

    let app = api::router(state);

    tracing::info!("listening on {}", config.listen_addr);
    let listener = tokio::net::TcpListener::bind(config.listen_addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}
