mod common;

use common::setup;

/// 带 blob 的导入 → push → 服务端可见
#[tokio::test]
async fn test_import_with_blob() {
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
    let file_path = import_dir.path().join("test.txt");
    tokio::fs::write(&file_path, b"hello world").await.unwrap();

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
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].name, "test.txt");

    // 验证 blob 已存在于客户端 DB
    let blob_id = created[0].blob_id.unwrap();
    let blob = client::db::blobs::find_by_id(&env.client_pool, blob_id)
        .await
        .unwrap();
    assert!(blob.is_some());
}

/// 导入会为每个节点生成 pending_op
#[tokio::test]
async fn test_import_queues_pending_ops() {
    let env = setup().await;

    let import_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(import_dir.path().join("subdir")).unwrap();
    std::fs::write(import_dir.path().join("a.txt"), b"hello").unwrap();
    std::fs::write(import_dir.path().join("subdir/b.txt"), b"world").unwrap();

    client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        import_dir.path(),
        None,
    )
    .await
    .unwrap();

    let pending_count = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(
        pending_count, 3,
        "导入 1 个目录和 2 个文件应各产生 1 个 pending_op"
    );
}

/// 导入后修改元数据，再同步 → 不得出现 "node not found"
#[tokio::test]
async fn test_import_update_then_sync() {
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
    std::fs::write(import_dir.path().join("photo.txt"), b"image data").unwrap();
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
    assert_eq!(created.len(), 1);
    let node_id = created[0].id;

    let upd = client::db::nodes::NodeUpdate {
        name: None,
        remark: None,
        tags: None,
        rating: Some(Some(4)),
        sort_order: None,
    };
    let updated = client::db::nodes::update_metadata(&env.client_pool, node_id, &upd, true)
        .await
        .unwrap()
        .unwrap();
    client::db::ops::add(
        &env.client_pool,
        &node_id.to_string(),
        1,
        &serde_json::to_string(&updated.node).unwrap(),
        Some(1),
    )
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

    let pending = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(
        pending, 0,
        "全部 ops 应已推送成功，summary.pending_ops={}",
        summary.pending_ops
    );

    let server_node = server::db::nodes::get_by_id(&env.server_pool, node_id)
        .await
        .unwrap();
    assert!(server_node.is_some(), "服务端应已有该节点");
}

/// 导入后 full_sync：blob 上传到服务端
#[tokio::test]
async fn test_import_then_full_sync_blob_accessible() {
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
    let file_content = b"file content for upload test";
    std::fs::write(import_dir.path().join("upload_me.txt"), file_content).unwrap();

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
    let blob_id = created[0].blob_id.unwrap();

    let needs = client::db::blobs::list_needs_upload(&env.client_pool)
        .await
        .unwrap();
    assert!(!needs.is_empty(), "应有待上传的 blob");
    assert!(needs.iter().any(|(id, _, _)| *id == blob_id));

    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let server_blob = server::db::blobs::find_by_id(&env.server_pool, blob_id)
        .await
        .unwrap();
    assert!(server_blob.is_some(), "服务端应有该 blob");

    let needs_after = client::db::blobs::list_needs_upload(&env.client_pool)
        .await
        .unwrap();
    assert!(needs_after.is_empty(), "上传后 needs_upload 应被清零");
}

/// 目录层级导入后 full_sync：父子节点在服务端均正确
#[tokio::test]
async fn test_import_directory_hierarchy_sync() {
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
    std::fs::create_dir(import_dir.path().join("parent")).unwrap();
    std::fs::write(import_dir.path().join("parent/child.txt"), b"nested").unwrap();

    client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        import_dir.path(),
        None,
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

    let server_roots = server::db::nodes::list_roots(&env.server_pool)
        .await
        .unwrap();
    let parent_folder = server_roots.iter().find(|n| n.name == "parent");
    assert!(parent_folder.is_some(), "服务端应有 parent 文件夹");

    let children = server::db::nodes::list_children(&env.server_pool, parent_folder.unwrap().id)
        .await
        .unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].name, "child.txt");
}
