mod common;

use common::{create_server_folder, setup};

/// bootstrap：空服务端 → 空客户端
#[tokio::test]
async fn test_bootstrap_empty() {
    let env = setup().await;
    let summary = client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.synced_nodes, 0);
    assert_eq!(summary.synced_blobs, 0);
    assert!(summary.server_connected);
}

/// bootstrap：服务端有节点 → 客户端同步到
#[tokio::test]
async fn test_bootstrap_with_nodes() {
    let env = setup().await;

    let root = create_server_folder(&env.server_pool, "Root", None).await;
    let _child = create_server_folder(&env.server_pool, "Child", Some(root.id)).await;

    let summary = client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.synced_nodes, 2);

    let roots = env.client_tree.list_roots(&env.client_cache);
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].node.name, "Root");

    let children = env.client_tree.list_children(
        root.id,
        domain::SortOrder::default(),
        &env.client_cache,
    );
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].node.name, "Child");
}

/// bootstrap 写入同步游标，后续 incremental_pull 正常
#[tokio::test]
async fn test_incremental_pull_after_bootstrap() {
    let env = setup().await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let _root = create_server_folder(&env.server_pool, "NewFolder", None).await;

    let summary = client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    assert!(summary.synced_nodes >= 1);

    let roots = env.client_tree.list_roots(&env.client_cache);
    assert!(roots.iter().any(|n| n.node.name == "NewFolder"));
}

/// 增量同步检测删除
#[tokio::test]
async fn test_incremental_detects_delete() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "WillDelete", None).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let roots = env.client_tree.list_roots(&env.client_cache);
    assert_eq!(roots.len(), 1);

    server::db::nodes::soft_delete(&env.server_pool, folder.id)
        .await
        .unwrap();

    client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let roots = env.client_tree.list_roots(&env.client_cache);
    assert!(roots.is_empty());
}

/// full_sync = push + pull
#[tokio::test]
async fn test_full_sync() {
    let env = setup().await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    create_server_folder(&env.server_pool, "ServerSide", None).await;

    let summary = client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    assert!(summary.synced_nodes >= 1);

    let roots = env.client_tree.list_roots(&env.client_cache);
    assert!(roots.iter().any(|n| n.node.name == "ServerSide"));
}

/// 状态查询
#[tokio::test]
async fn test_sync_status() {
    let env = setup().await;

    let summary = client::sync::status(&env.client_pool, Some(&env.server_url))
        .await
        .unwrap();
    assert!(summary.server_connected);
    assert_eq!(summary.pending_ops, 0);
}

/// 多次 bootstrap 幂等
#[tokio::test]
async fn test_bootstrap_idempotent() {
    let env = setup().await;

    create_server_folder(&env.server_pool, "Stable", None).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let roots = env.client_tree.list_roots(&env.client_cache);
    assert_eq!(roots.len(), 1);
}

/// 服务端更新节点后，客户端增量同步能看到更新
#[tokio::test]
async fn test_server_update_syncs_to_client() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "Original", None).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let before = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.node.name, "Original");

    server::db::nodes::update_metadata(
        &env.server_pool,
        folder.id,
        &server::db::nodes::NodeUpdate {
            name: Some("Renamed".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
    )
    .await
    .unwrap();

    client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let after = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.node.name, "Renamed", "增量同步应更新节点名称");
}
