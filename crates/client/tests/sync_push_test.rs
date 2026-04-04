mod common;

use client::pin_download::PinDownloadState;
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
    client::pending::enqueue_delete(&env.client_pool, folder.id, folder.version)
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
    client::pending::enqueue_create(&env.client_pool, &node)
        .await
        .unwrap();

    // 第一次 push
    client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();

    // 重试
    client::pending::enqueue_create(&env.client_pool, &node)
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
    client::pending::enqueue_delete(&env.client_pool, folder.id, folder.version)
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

#[tokio::test]
async fn test_delete_unsynced_import_discards_local_subtree_without_conflict() {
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
    std::fs::write(import_dir.path().join("temp.txt"), b"temp").unwrap();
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
    let imported = created
        .into_iter()
        .find(|node| node.node_type == NodeType::File)
        .expect("应导入一个文件节点");

    let state = client::AppState {
        db: env.client_pool.clone(),
        cache: env.client_cache.clone(),
        tree: env.client_tree.clone(),
        server_url: Some(env.server_url.clone()),
        pin_state: PinDownloadState::new(),
        broadcaster: env.broadcaster.clone(),
    };
    let affected = client::services::nodes::delete_node(&state, imported.id)
        .await
        .ok()
        .expect("删除未同步导入节点应成功");
    assert_eq!(affected, 1);

    assert!(
        client::db::nodes::get_by_id(&env.client_pool, imported.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        client::db::ops::pending_count(&env.client_pool)
            .await
            .unwrap(),
        0
    );
    assert!(
        client::db::blobs::list_needs_upload(&env.client_pool)
            .await
            .unwrap()
            .is_empty()
    );

    let summary = client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.pending_ops, 0);

    assert!(
        server::db::nodes::get_by_id(&env.server_pool, imported.id)
            .await
            .unwrap()
            .is_none()
    );
    let roots = env.client_tree.list_roots(&env.client_cache).await;
    assert!(roots.iter().all(|n| !n.node.name.starts_with("conflict")));
}

#[tokio::test]
async fn test_delete_ancestor_after_local_child_update_leaves_no_orphan_pending() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "Parent", None).await;
    let child = create_server_folder(&env.server_pool, "Child", Some(folder.id)).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let patch = client::db::nodes::NodeUpdate {
        name: Some("ChildLocalRename".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    client::db::nodes::update_metadata(&env.client_pool, child.id, &patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(&env.client_pool, child.id, &patch, child.version)
        .await
        .unwrap();

    client::db::nodes::soft_delete(&env.client_pool, folder.id)
        .await
        .unwrap();
    client::pending::enqueue_delete(&env.client_pool, folder.id, folder.version)
        .await
        .unwrap();

    let summary = client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    assert_eq!(summary.pending_ops, 0);
    assert_eq!(
        client::db::ops::pending_count(&env.client_pool)
            .await
            .unwrap(),
        0
    );
    assert!(
        client::db::nodes::get_by_id(&env.client_pool, folder.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        client::db::nodes::get_by_id(&env.client_pool, child.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        server::db::nodes::get_by_id(&env.server_pool, folder.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        server::db::nodes::get_by_id(&env.server_pool, child.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn test_push_update_can_clear_nullable_fields() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "Editable", None).await;
    server::db::nodes::update_metadata(
        &env.server_pool,
        folder.id,
        &server::db::nodes::NodeUpdate {
            name: None,
            remark: Some(Some("note".to_string())),
            tags: None,
            rating: Some(Some(5)),
            sort_order: None,
        },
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

    let patch = client::db::nodes::NodeUpdate {
        name: None,
        remark: Some(None),
        tags: None,
        rating: Some(None),
        sort_order: None,
    };
    let updated = client::db::nodes::update_metadata(&env.client_pool, folder.id, &patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(
        &env.client_pool,
        folder.id,
        &patch,
        updated.node.version - 1,
    )
    .await
    .unwrap();

    let pushed = client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();
    assert_eq!(pushed, 1);

    let server_node = server::db::nodes::get_by_id(&env.server_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert!(server_node.remark.is_none());
    assert!(server_node.rating.is_none());
}

#[tokio::test]
async fn test_push_rejected_update_materializes_local_conflict_and_clears_pending() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "WillDisappear", None).await;
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let patch = client::db::nodes::NodeUpdate {
        name: Some("LocalRename".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    client::db::nodes::update_metadata(&env.client_pool, folder.id, &patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(&env.client_pool, folder.id, &patch, 1)
        .await
        .unwrap();

    server::db::nodes::soft_delete(&env.server_pool, folder.id)
        .await
        .unwrap();

    let summary = client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    assert_eq!(summary.pending_ops, 0);

    let pending = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(pending, 0, "冲突已被落盘后，不应继续保留 pending op");

    let local = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap();
    assert!(
        local.is_none(),
        "服务端已删除的原节点应被 authoritative pull 移除"
    );

    let roots = env.client_tree.list_roots(&env.client_cache).await;
    let conflict_root = roots
        .iter()
        .find(|n| n.node.name.starts_with("conflict"))
        .expect("应创建本地 conflict 根目录");
    let conflict_children = env
        .client_tree
        .list_children(
            conflict_root.node.id,
            conflict_root.node.sort_order,
            &env.client_cache,
        )
        .await;
    assert!(
        conflict_children
            .iter()
            .any(|n| n.node.name == "LocalRename"
                && n.sync_status == domain::SyncStatus::ConflictLocal),
        "被远端删除拒绝的本地元数据修改应保留到 conflict 树中"
    );
}

#[tokio::test]
async fn test_metadata_conflict_creates_sibling_local_copy() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "Shared", None).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let patch = client::db::nodes::NodeUpdate {
        name: Some("LocalRename".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    client::db::nodes::update_metadata(&env.client_pool, folder.id, &patch, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(&env.client_pool, folder.id, &patch, folder.version)
        .await
        .unwrap();

    server::db::nodes::update_metadata(
        &env.server_pool,
        folder.id,
        &server::db::nodes::NodeUpdate {
            name: Some("ServerRename".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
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

    let shared = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared.node.name, "ServerRename");

    let roots = env.client_tree.list_roots(&env.client_cache).await;
    let local_copy = roots
        .iter()
        .find(|n| n.node.name.starts_with("LocalRename"))
        .expect("应保留一个本地 sibling copy");
    assert_eq!(local_copy.sync_status, domain::SyncStatus::ConflictLocal);
}

#[tokio::test]
async fn test_move_into_removed_parent_restores_server_and_lands_in_conflict_tree() {
    let env = setup().await;

    let origin = create_server_folder(&env.server_pool, "Origin", None).await;
    let dest = create_server_folder(&env.server_pool, "Dest", None).await;
    let child = create_server_folder(&env.server_pool, "Child", Some(origin.id)).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    client::db::nodes::move_node(&env.client_pool, child.id, Some(dest.id))
        .await
        .unwrap();
    client::pending::enqueue_move(&env.client_pool, child.id, Some(dest.id), child.version)
        .await
        .unwrap();

    server::db::nodes::soft_delete(&env.server_pool, dest.id)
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

    let restored = client::db::nodes::get_by_id(&env.client_pool, child.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.node.parent_id, Some(origin.id));

    let roots = env.client_tree.list_roots(&env.client_cache).await;
    let conflict_root = roots
        .iter()
        .find(|n| n.node.name.starts_with("conflict"))
        .expect("应创建本地 conflict 根目录");
    let conflict_top = env
        .client_tree
        .list_children(
            conflict_root.node.id,
            conflict_root.node.sort_order,
            &env.client_cache,
        )
        .await;
    let conflict_dest = conflict_top
        .iter()
        .find(|n| n.node.name == "Dest")
        .expect("目标路径应出现在 conflict 树下");
    let conflict_nodes = env
        .client_tree
        .list_children(
            conflict_dest.node.id,
            conflict_dest.node.sort_order,
            &env.client_cache,
        )
        .await;
    assert!(conflict_nodes.iter().any(|n| n.node.name == "Child"));
}

#[tokio::test]
async fn test_delete_ancestor_conflict_prefers_remote_subtree_without_conflict_copy() {
    let env = setup().await;

    let folder_a = create_server_folder(&env.server_pool, "A", None).await;
    let folder_b = create_server_folder(&env.server_pool, "B", Some(folder_a.id)).await;
    let folder_c = create_server_folder(&env.server_pool, "C", Some(folder_b.id)).await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    client::db::nodes::soft_delete(&env.client_pool, folder_a.id)
        .await
        .unwrap();
    client::pending::enqueue_delete(&env.client_pool, folder_a.id, folder_a.version)
        .await
        .unwrap();

    server::db::nodes::update_metadata(
        &env.server_pool,
        folder_b.id,
        &server::db::nodes::NodeUpdate {
            name: Some("B-remote".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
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

    let shared_b = client::db::nodes::get_by_id(&env.client_pool, folder_b.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared_b.node.name, "B-remote");

    let shared_a = client::db::nodes::get_by_id(&env.client_pool, folder_a.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared_a.node.parent_id, None);

    let shared_c = client::db::nodes::get_by_id(&env.client_pool, folder_c.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared_c.node.parent_id, Some(folder_b.id));

    let roots = env.client_tree.list_roots(&env.client_cache).await;
    assert!(roots.iter().all(|n| !n.node.name.starts_with("conflict")));
}
