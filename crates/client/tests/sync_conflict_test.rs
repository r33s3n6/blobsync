mod common;

use common::{ClientEnv, TestEnv, create_client, create_server_folder, setup};

async fn bootstrap_main(env: &TestEnv) {
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
}

async fn bootstrap_peer(client_env: &ClientEnv, server_url: &str) {
    client::sync::bootstrap(
        &client_env.pool,
        &client_env.cache,
        &client_env.tree,
        server_url,
        &client_env.broadcaster,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn test_cross_client_metadata_conflict_creates_local_copy() {
    let env = setup().await;
    let peer = create_client().await;
    let folder = create_server_folder(&env.server_pool, "Shared", None).await;

    bootstrap_main(&env).await;
    bootstrap_peer(&peer, &env.server_url).await;

    let local_patch = client::db::nodes::NodeUpdate {
        name: Some("LocalRename".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    client::db::nodes::update_metadata(&peer.pool, folder.id, &local_patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(&peer.pool, folder.id, &local_patch, folder.version)
        .await
        .unwrap();

    let remote_patch = client::db::nodes::NodeUpdate {
        name: Some("ServerRename".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    let updated = client::db::nodes::update_metadata(&env.client_pool, folder.id, &remote_patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(
        &env.client_pool,
        folder.id,
        &remote_patch,
        updated.node.version - 1,
    )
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

    let summary = client::sync::full_sync(
        &peer.pool,
        &peer.cache,
        &peer.tree,
        &env.server_url,
        &peer.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.pending_ops, 0);

    let shared = client::db::nodes::get_by_id(&peer.pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared.node.name, "ServerRename");

    let roots = peer.tree.list_roots(&peer.cache).await;
    let local_copy = roots
        .iter()
        .find(|n| n.node.name.starts_with("LocalRename"))
        .expect("应保留本地 sibling copy");
    assert_eq!(local_copy.sync_status, domain::SyncStatus::ConflictLocal);
}

#[tokio::test]
async fn test_cross_client_remote_delete_preserves_local_metadata_conflict() {
    let env = setup().await;
    let peer = create_client().await;
    let folder = create_server_folder(&env.server_pool, "WillDisappear", None).await;

    bootstrap_main(&env).await;
    bootstrap_peer(&peer, &env.server_url).await;

    let local_patch = client::db::nodes::NodeUpdate {
        name: Some("LocalRename".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    client::db::nodes::update_metadata(&peer.pool, folder.id, &local_patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(&peer.pool, folder.id, &local_patch, folder.version)
        .await
        .unwrap();

    client::db::nodes::soft_delete(&env.client_pool, folder.id)
        .await
        .unwrap();
    client::pending::enqueue_delete(&env.client_pool, folder.id, folder.version)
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

    let summary = client::sync::full_sync(
        &peer.pool,
        &peer.cache,
        &peer.tree,
        &env.server_url,
        &peer.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.pending_ops, 0);
    assert_eq!(client::db::ops::pending_count(&peer.pool).await.unwrap(), 0);

    let local = client::db::nodes::get_by_id(&peer.pool, folder.id)
        .await
        .unwrap();
    assert!(local.is_none(), "服务端已删除的原节点应被 authoritative pull 移除");

    let roots = peer.tree.list_roots(&peer.cache).await;
    let conflict_root = roots
        .iter()
        .find(|n| n.node.name.starts_with("conflict"))
        .expect("应创建本地 conflict 根目录");
    let conflict_children = peer
        .tree
        .list_children(conflict_root.node.id, conflict_root.node.sort_order, &peer.cache)
        .await;
    assert!(
        conflict_children.iter().any(|n| {
            n.node.name == "LocalRename" && n.sync_status == domain::SyncStatus::ConflictLocal
        }),
        "被云端删除拒绝的本地修改应保留到 conflict 树中"
    );
}

#[tokio::test]
async fn test_cross_client_removed_parent_conflict_preserves_local_move() {
    let env = setup().await;
    let peer = create_client().await;
    let origin = create_server_folder(&env.server_pool, "Origin", None).await;
    let dest = create_server_folder(&env.server_pool, "Dest", None).await;
    let child = create_server_folder(&env.server_pool, "Child", Some(origin.id)).await;

    bootstrap_main(&env).await;
    bootstrap_peer(&peer, &env.server_url).await;

    client::db::nodes::move_node(&peer.pool, child.id, Some(dest.id))
        .await
        .unwrap();
    client::pending::enqueue_move(&peer.pool, child.id, Some(dest.id), child.version)
        .await
        .unwrap();

    client::db::nodes::soft_delete(&env.client_pool, dest.id)
        .await
        .unwrap();
    client::pending::enqueue_delete(&env.client_pool, dest.id, dest.version)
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

    let summary = client::sync::full_sync(
        &peer.pool,
        &peer.cache,
        &peer.tree,
        &env.server_url,
        &peer.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.pending_ops, 0);

    let restored = client::db::nodes::get_by_id(&peer.pool, child.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.node.parent_id, Some(origin.id));

    let roots = peer.tree.list_roots(&peer.cache).await;
    let conflict_root = roots
        .iter()
        .find(|n| n.node.name.starts_with("conflict"))
        .expect("应创建本地 conflict 根目录");
    let conflict_top = peer
        .tree
        .list_children(conflict_root.node.id, conflict_root.node.sort_order, &peer.cache)
        .await;
    let conflict_dest = conflict_top
        .iter()
        .find(|n| n.node.name == "Dest")
        .expect("目标路径应出现在 conflict 树下");
    let conflict_nodes = peer
        .tree
        .list_children(conflict_dest.node.id, conflict_dest.node.sort_order, &peer.cache)
        .await;
    assert!(conflict_nodes.iter().any(|n| n.node.name == "Child"));
}

#[tokio::test]
async fn test_cross_client_delete_conflict_preserves_local_subtree_shape() {
    let env = setup().await;
    let peer = create_client().await;
    let folder_a = create_server_folder(&env.server_pool, "A", None).await;
    let folder_b = create_server_folder(&env.server_pool, "B", Some(folder_a.id)).await;
    let _folder_c = create_server_folder(&env.server_pool, "C", Some(folder_b.id)).await;

    bootstrap_main(&env).await;
    bootstrap_peer(&peer, &env.server_url).await;

    client::db::nodes::soft_delete(&peer.pool, folder_a.id)
        .await
        .unwrap();
    client::pending::enqueue_delete(&peer.pool, folder_a.id, folder_a.version)
        .await
        .unwrap();

    let remote_patch = client::db::nodes::NodeUpdate {
        name: Some("B-remote".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    let updated = client::db::nodes::update_metadata(&env.client_pool, folder_b.id, &remote_patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(
        &env.client_pool,
        folder_b.id,
        &remote_patch,
        updated.node.version - 1,
    )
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

    let summary = client::sync::full_sync(
        &peer.pool,
        &peer.cache,
        &peer.tree,
        &env.server_url,
        &peer.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.pending_ops, 0);

    let shared_b = client::db::nodes::get_by_id(&peer.pool, folder_b.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared_b.node.name, "B-remote");

    let roots = peer.tree.list_roots(&peer.cache).await;
    let conflict_root = roots
        .iter()
        .find(|n| n.node.name.starts_with("conflict"))
        .expect("应创建本地 conflict 根目录");
    let conflict_a = peer
        .tree
        .list_children(conflict_root.node.id, conflict_root.node.sort_order, &peer.cache)
        .await;
    let conflict_a = conflict_a
        .iter()
        .find(|n| n.node.name == "A")
        .expect("应保留本地删除前的 A 子树");
    let conflict_b = peer
        .tree
        .list_children(conflict_a.node.id, conflict_a.node.sort_order, &peer.cache)
        .await;
    let conflict_b = conflict_b
        .iter()
        .find(|n| n.node.name == "B")
        .expect("conflict 树应保留本地视角下的旧路径 B");
    let conflict_c = peer
        .tree
        .list_children(conflict_b.node.id, conflict_b.node.sort_order, &peer.cache)
        .await;
    assert!(conflict_c.iter().any(|n| n.node.name == "C"));
}