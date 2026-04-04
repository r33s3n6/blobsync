mod common;

use common::{create_client, create_client_folder, create_server_folder, setup};
use domain::{BlobFact, BlobId, Node, NodeId, NodeType, ServerBlob, SortOrder, VariantStatus};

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

    let roots = env.client_tree.list_roots(&env.client_cache).await;
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].node.name, "Root");

    let children = env
        .client_tree
        .list_children(root.id, domain::SortOrder::default(), &env.client_cache)
        .await;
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

    let roots = env.client_tree.list_roots(&env.client_cache).await;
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

    let roots = env.client_tree.list_roots(&env.client_cache).await;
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

    let roots = env.client_tree.list_roots(&env.client_cache).await;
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

    let roots = env.client_tree.list_roots(&env.client_cache).await;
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

    let roots = env.client_tree.list_roots(&env.client_cache).await;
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

#[tokio::test]
async fn test_server_delete_removes_synced_client_created_folder() {
    let env = setup().await;
    let peer = create_client().await;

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
        &peer.pool,
        &peer.cache,
        &peer.tree,
        &env.server_url,
        &peer.broadcaster,
    )
    .await
    .unwrap();

    let folder = create_client_folder(&env.client_pool, "ClientRoot", None).await;

    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    client::sync::full_sync(
        &peer.pool,
        &peer.cache,
        &peer.tree,
        &env.server_url,
        &peer.broadcaster,
    )
    .await
    .unwrap();

    assert!(
        client::db::nodes::get_by_id(&peer.pool, folder.id)
            .await
            .unwrap()
            .is_some(),
        "对端应已看到客户端创建的文件夹"
    );

    server::db::nodes::update_metadata(
        &env.server_pool,
        folder.id,
        &server::db::nodes::NodeUpdate {
            name: None,
            remark: None,
            tags: None,
            rating: Some(Some(1)),
            sort_order: None,
        },
    )
    .await
    .unwrap();
    server::db::nodes::soft_delete(&env.server_pool, folder.id)
        .await
        .unwrap();

    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    client::sync::full_sync(
        &peer.pool,
        &peer.cache,
        &peer.tree,
        &env.server_url,
        &peer.broadcaster,
    )
    .await
    .unwrap();

    assert!(
        client::db::nodes::get_by_id(&env.client_pool, folder.id)
            .await
            .unwrap()
            .is_none(),
        "原客户端应收敛为服务端删除结果"
    );
    assert!(
        client::db::nodes::get_by_id(&peer.pool, folder.id)
            .await
            .unwrap()
            .is_none(),
        "对端客户端也应收敛为服务端删除结果"
    );
}

#[tokio::test]
async fn test_bootstrap_prunes_missing_synced_nodes() {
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

    let folder = create_client_folder(&env.client_pool, "BootstrapGone", None).await;

    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    server::db::nodes::soft_delete(&env.server_pool, folder.id)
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

    assert!(
        client::db::nodes::get_by_id(&env.client_pool, folder.id)
            .await
            .unwrap()
            .is_none(),
        "bootstrap 应清理快照中不存在的已同步节点"
    );
}

#[tokio::test]
async fn test_blob_variant_status_change_does_not_emit_sync_change() {
    let env = setup().await;

    let blob = ServerBlob {
        fact: BlobFact {
            id: BlobId::new(),
            content_hash: "11".repeat(32),
            size_bytes: 4,
            mime: "image/png".to_string(),
            ext: "png".to_string(),
            created_at: chrono::Utc::now(),
        },
        thumbnail_status: VariantStatus::Pending,
        resampled_status: VariantStatus::Pending,
    };
    server::db::blobs::insert(&env.server_pool, &blob)
        .await
        .unwrap();

    let now = chrono::Utc::now();
    let node = Node {
        id: NodeId::new(),
        parent_id: None,
        name: "photo.png".to_string(),
        node_type: NodeType::File,
        blob_id: Some(blob.id),
        sort_order: SortOrder::default(),
        remark: None,
        tags: vec![],
        rating: None,
        version: 1,
        deleted: false,
        created_at: now,
        updated_at: now,
    };
    server::db::nodes::insert(&env.server_pool, &node)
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

    let before = client::db::blobs::find_by_id(&env.client_pool, blob.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.content_hash, blob.content_hash);

    let seq_before = server::db::nodes::latest_seq(&env.server_pool)
        .await
        .unwrap();

    server::db::blobs::set_thumbnail_status(&env.server_pool, blob.id, VariantStatus::Done)
        .await
        .unwrap();

    let seq_after = server::db::nodes::latest_seq(&env.server_pool)
        .await
        .unwrap();
    assert_eq!(
        seq_after, seq_before,
        "blob 变体状态变化不应写入 node change_log"
    );

    let summary = client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.synced_nodes, 0);

    let after = client::db::blobs::find_by_id(&env.client_pool, blob.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after, before);
}
