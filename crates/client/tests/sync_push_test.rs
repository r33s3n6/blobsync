mod common;

use common::{create_client_folder, create_server_folder, setup};
use domain::{Node, NodeType, SortOrder};

/// push 本地创建的节点到服务端
#[tokio::test]
async fn test_push_create() {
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

    let node = create_client_folder(&env.client_pool, "ClientFolder", None).await;

    let pushed = client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();
    assert_eq!(pushed, 1);

    let server_node = server::db::nodes::get_by_id(&env.server_pool, node.id)
        .await
        .unwrap();
    assert!(server_node.is_some());
    assert_eq!(server_node.unwrap().name, "ClientFolder");
}

/// push 删除操作
#[tokio::test]
async fn test_push_delete() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "ToDelete", None).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    client::db::nodes::soft_delete(&env.client_pool, folder.id)
        .await
        .unwrap();
    client::db::ops::add(&env.client_pool, &folder.id.to_string(), 2, "{}", None)
        .await
        .unwrap();

    let pushed = client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();
    assert_eq!(pushed, 1);

    let server_node = server::db::nodes::get_by_id(&env.server_pool, folder.id)
        .await
        .unwrap();
    assert!(server_node.is_none());
}

/// push 幂等：重复 push 不产生重复节点
#[tokio::test]
async fn test_push_idempotent() {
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

    let now = chrono::Utc::now();
    let node = Node {
        id: domain::NodeId::new(),
        parent_id: None,
        name: "IdempotentNode".to_string(),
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
    client::db::nodes::insert(&env.client_pool, &node, domain::SyncStatus::LocalOnly)
        .await
        .unwrap();
    client::db::ops::add(
        &env.client_pool,
        &node.id.to_string(),
        0,
        &serde_json::to_string(&node).unwrap(),
        None,
    )
    .await
    .unwrap();

    // 第一次 push
    client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();

    // 重试
    client::db::ops::add(
        &env.client_pool,
        &node.id.to_string(),
        0,
        &serde_json::to_string(&node).unwrap(),
        None,
    )
    .await
    .unwrap();
    let pushed = client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();
    assert_eq!(pushed, 1, "重复 CREATE 应幂等返回 OK");

    let server_nodes = server::db::nodes::list_roots(&env.server_pool)
        .await
        .unwrap();
    assert_eq!(
        server_nodes
            .iter()
            .filter(|n| n.name == "IdempotentNode")
            .count(),
        1
    );
}

/// push 成功后节点 sync_status 应变为 Synced
#[tokio::test]
async fn test_push_updates_sync_status_to_synced() {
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

    let node = create_client_folder(&env.client_pool, "WillBeSynced", None).await;

    let before = client::db::nodes::get_by_id(&env.client_pool, node.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.sync_status, domain::SyncStatus::LocalOnly);

    client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();

    let after = client::db::nodes::get_by_id(&env.client_pool, node.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        after.sync_status,
        domain::SyncStatus::Synced,
        "push 成功后 sync_status 应变为 Synced"
    );
}

/// 删除节点 push 后，DB 行的 sync_status 变为 Synced
#[tokio::test]
async fn test_push_delete_updates_sync_status() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "DeleteMe", None).await;
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    client::db::nodes::soft_delete(&env.client_pool, folder.id)
        .await
        .unwrap();
    client::db::ops::add(&env.client_pool, &folder.id.to_string(), 2, "{}", None)
        .await
        .unwrap();

    client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();

    let row: Option<(i32,)> = sqlx::query_as("SELECT sync_status FROM nodes WHERE id = ?")
        .bind(folder.id.0.as_bytes().as_slice())
        .fetch_optional(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(
        row.unwrap().0,
        0,
        "删除 push 成功后 sync_status 应为 Synced(0)"
    );
}

/// full_sync 后所有本地创建的节点 sync_status 都变为 Synced
#[tokio::test]
async fn test_full_sync_clears_all_local_status() {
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

    let import_dir = tempfile::tempdir().unwrap();
    std::fs::write(import_dir.path().join("a.txt"), b"aaa").unwrap();
    std::fs::write(import_dir.path().join("b.txt"), b"bbb").unwrap();
    std::fs::write(import_dir.path().join("c.txt"), b"ccc").unwrap();

    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        import_dir.path(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(created.len(), 3);

    for node in &created {
        let cn = client::db::nodes::get_by_id(&env.client_pool, node.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cn.sync_status, domain::SyncStatus::LocalOnly);
    }

    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    for node in &created {
        let cn = client::db::nodes::get_by_id(&env.client_pool, node.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            cn.sync_status,
            domain::SyncStatus::Synced,
            "节点 {} full_sync 后应为 Synced",
            node.name
        );
    }

    let pending = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(pending, 0);
}
