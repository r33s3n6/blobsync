use client::{AppState, Config, api, cache, db, pin_download, tree};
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

    // 从数据库加载内存树
    let node_tree = tree::NodeTree::new();
    let all_nodes = db::nodes::list_all(&pool).await.unwrap_or_default();
    // 批量加载 blob 元数据和缓存状态
    let blob_infos: Vec<(domain::BlobId, tree::BlobInfo)> = {
        let blob_rows = db::blobs::list_all_with_cache(&pool).await.unwrap_or_default();
        blob_rows.into_iter().map(|(blob, cache)| {
            let info = tree::BlobInfo {
                mime: blob.mime,
                has_original: cache.has_original,
                has_resampled: cache.has_resampled,
                has_thumbnail: cache.has_thumbnail,
            };
            (blob.id, info)
        }).collect()
    };
    node_tree.load(all_nodes, blob_infos);
    tracing::info!("内存树加载完成");

    let pin_state = pin_download::PinDownloadState::new();

    let state = AppState {
        db: pool.clone(),
        cache: blob_cache.clone(),
        tree: node_tree.clone(),
        server_url: config.server_url.clone(),
        pin_state: pin_state.clone(),
    };

    // 启动后台 pin 下载循环（自动恢复未完成的下载）
    pin_download::spawn_pin_download_loop(
        pool,
        blob_cache,
        node_tree,
        config.server_url.clone(),
        pin_state,
    );

    let app = api::router(state);

    tracing::info!("client listening on {}", config.listen_addr);
    let listener = tokio::net::TcpListener::bind(config.listen_addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}
