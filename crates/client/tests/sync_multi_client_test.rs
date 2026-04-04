mod common;

use common::{create_client, create_server_folder, setup};
use domain::{BlobFact, BlobId, Node, NodeId, NodeType, ServerBlob, SortOrder, VariantStatus};

/// 两客户端同步：A 导入 → A push → B bootstrap → B 可见
#[tokio::test]
async fn test_two_client_sync() {
    let env = setup().await;

    // 客户端 A bootstrap + 导入 + sync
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
    std::fs::write(import_dir.path().join("shared.txt"), b"shared content").unwrap();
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

    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    // 客户端 B bootstrap
    let b = create_client().await;
    let summary_b =
        client::sync::bootstrap(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
            .await
            .unwrap();
    assert!(summary_b.synced_nodes >= 1, "B 应同步到 A 创建的节点");

    let b_roots = b.tree.list_roots(&b.cache).await;
    assert!(
        b_roots.iter().any(|n| n.node.name == "shared.txt"),
        "B 应能查看到 shared.txt"
    );

    let b_node = b_roots
        .iter()
        .find(|n| n.node.name == "shared.txt")
        .unwrap();
    assert_eq!(b_node.sync_status, domain::SyncStatus::Synced);
    assert_eq!(b_node.pin_level, domain::CacheTier::None);
}

/// 本地修改 pin_level 不产生 pending_op，不影响 sync_status
#[tokio::test]
async fn test_pin_level_is_local_only() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "PinTest", None).await;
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
    assert_eq!(before.sync_status, domain::SyncStatus::Synced);
    assert_eq!(before.pin_level, domain::CacheTier::None);

    client::db::nodes::set_pin_level(&env.client_pool, folder.id, domain::CacheTier::Full)
        .await
        .unwrap();

    let after = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.pin_level, domain::CacheTier::Full);
    assert_eq!(
        after.sync_status,
        domain::SyncStatus::Synced,
        "修改 pin_level 不应改变 sync_status"
    );

    let pending = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(pending, 0, "修改 pin_level 不应产生 pending_op");
}

/// 客户端 A 删除 → sync → 客户端 B pull → B 也看不到
#[tokio::test]
async fn test_cross_client_delete() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "SharedDoc", None).await;

    // A bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    // B bootstrap
    let b = create_client().await;
    client::sync::bootstrap(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    // A 删除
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

    // B 增量拉取
    client::sync::incremental_pull(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    let b_all = client::db::nodes::list_all(&b.pool).await.unwrap();
    assert!(
        !b_all.iter().any(|n| n.node.id == folder.id),
        "A 删除后 B 增量同步应不再看到该节点"
    );
}

/// 客户端 A 修改元数据 → sync → 客户端 B pull → B 看到更新
#[tokio::test]
async fn test_cross_client_metadata_update() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "WillRename", None).await;

    // A bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    // B bootstrap
    let b = create_client().await;
    client::sync::bootstrap(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    // A 修改名称
    let upd = client::db::nodes::NodeUpdate {
        name: Some("Renamed".to_string()),
        remark: None,
        tags: None,
        rating: None,
        sort_order: None,
    };
    let updated = client::db::nodes::update_metadata(&env.client_pool, folder.id, &upd, true)
        .await
        .unwrap()
        .unwrap();
    client::pending::enqueue_update(&env.client_pool, folder.id, &upd, updated.node.version - 1)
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

    // B 增量拉取
    client::sync::incremental_pull(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    let b_node = client::db::nodes::get_by_id(&b.pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b_node.node.name, "Renamed", "B 应看到 A 的重命名");
}

/// 关键回归：A 上传新文件 → A full_sync → B 增量 pull → B 能找到 blob 元数据
#[tokio::test]
async fn test_incremental_pull_includes_blob_metadata() {
    let env = setup().await;

    // B 先做 bootstrap（此时服务端空）
    let b = create_client().await;
    client::sync::bootstrap(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    // A 导入一个图片文件并同步到服务端
    let import_dir = tempfile::tempdir().unwrap();
    let img_data = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0\x90wS\xde\0\0\0\x0cIDATx\x9cc\xf8\x0f\0\0\x01\x01\0\x05\x18\xd8N\0\0\0\0IEND\xaeB`\x82";
    std::fs::write(import_dir.path().join("photo.png"), img_data).unwrap();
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

    // B 做增量 pull
    client::sync::incremental_pull(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    // B 应能看到节点
    let b_all = client::db::nodes::list_all(&b.pool).await.unwrap();
    let b_node = b_all.iter().find(|n| n.node.name == "photo.png");
    assert!(b_node.is_some(), "B 增量同步后应能看到 photo.png 节点");

    // B 的 blob 元数据必须存在
    let blob_id = b_node
        .unwrap()
        .node
        .blob_id
        .expect("photo.png 应有 blob_id");
    let blob = client::db::blobs::find_by_id(&b.pool, blob_id)
        .await
        .unwrap();
    assert!(
        blob.is_some(),
        "增量同步后 B 必须持有 blob 元数据，否则无法显示缩略图/下载文件"
    );

    let blob = blob.unwrap();
    assert!(!blob.content_hash.is_empty(), "blob content_hash 不能为空");
}

/// 在服务端直接写入文件节点（绕过 HTTP API，模拟服务端导入场景）
async fn create_server_blob_node(
    env: &common::TestEnv,
    name: &str,
    content: &[u8],
    parent_id: Option<NodeId>,
) -> (Node, ServerBlob) {
    let blob_store = server::blob_store::BlobStore::new(env._server_dir.path().join("blobs"));
    let (hash, _) = blob_store.store(content).await.unwrap();

    let mime = mime_guess::from_path(name)
        .first_or_octet_stream()
        .to_string();
    let ext = std::path::Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_string())
        .unwrap_or_default();

    let blob = ServerBlob {
        fact: BlobFact {
            id: BlobId::new(),
            content_hash: hash,
            size_bytes: content.len() as i64,
            mime: mime.clone(),
            ext,
            created_at: chrono::Utc::now(),
        },
        thumbnail_status: VariantStatus::initial_thumbnail(&mime),
        resampled_status: VariantStatus::initial_resampled(&mime),
    };
    server::db::blobs::insert(&env.server_pool, &blob)
        .await
        .unwrap();

    let now = chrono::Utc::now();
    let node = Node {
        id: NodeId::new(),
        parent_id,
        name: name.to_string(),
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

    (node, blob)
}

/// 服务端直接写入两个文件 → C0 bootstrap → 再写一个 → C0 incremental_pull
/// C0 应在三个文件的 blobs 都能找到元数据
#[tokio::test]
async fn test_server_upload_bootstrap_then_incremental_blob_accessible() {
    let env = setup().await;

    let (_n1, b1) = create_server_blob_node(&env, "doc1.txt", b"content of doc1", None).await;
    let (_n2, b2) = create_server_blob_node(&env, "doc2.txt", b"content of doc2", None).await;

    let c0 = create_client().await;
    client::sync::bootstrap(
        &c0.pool,
        &c0.cache,
        &c0.tree,
        &env.server_url,
        &c0.broadcaster,
    )
    .await
    .unwrap();

    let blob1 = client::db::blobs::find_by_id(&c0.pool, b1.id)
        .await
        .unwrap();
    assert!(blob1.is_some(), "bootstrap 后 C0 应有 doc1 的 blob 元数据");
    let blob2 = client::db::blobs::find_by_id(&c0.pool, b2.id)
        .await
        .unwrap();
    assert!(blob2.is_some(), "bootstrap 后 C0 应有 doc2 的 blob 元数据");

    let (_n3, b3) = create_server_blob_node(&env, "doc3.txt", b"content of doc3", None).await;

    client::sync::incremental_pull(
        &c0.pool,
        &c0.cache,
        &c0.tree,
        &env.server_url,
        &c0.broadcaster,
    )
    .await
    .unwrap();

    let blob3 = client::db::blobs::find_by_id(&c0.pool, b3.id)
        .await
        .unwrap();
    assert!(blob3.is_some(), "增量 pull 后 C0 应有 doc3 的 blob 元数据");
    assert_eq!(
        blob3.unwrap().content_hash,
        b3.content_hash,
        "content_hash 应与服务端一致"
    );
}

/// 两客户端互相上传文件，通过增量 pull 各自都能拿到对方的 blob 元数据
#[tokio::test]
async fn test_two_clients_cross_upload_blobs_accessible() {
    let env = setup().await;

    let b = create_client().await;
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();
    client::sync::bootstrap(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    // A 上传 file_a.txt
    let import_dir_a = tempfile::tempdir().unwrap();
    std::fs::write(import_dir_a.path().join("file_a.txt"), b"a's content").unwrap();
    client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        import_dir_a.path(),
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

    // B 上传 file_b.txt
    let import_dir_b = tempfile::tempdir().unwrap();
    std::fs::write(import_dir_b.path().join("file_b.txt"), b"b's content").unwrap();
    client::import::import_directory(
        &b.pool,
        &b.cache,
        &b.tree,
        &b.broadcaster,
        import_dir_b.path(),
        None,
    )
    .await
    .unwrap();
    client::sync::full_sync(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    // A 增量 pull → 应获得 file_b 的 blob 元数据
    client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let a_nodes = client::db::nodes::list_all(&env.client_pool).await.unwrap();
    let a_file_b = a_nodes.iter().find(|n| n.node.name == "file_b.txt");
    assert!(a_file_b.is_some(), "A 增量 pull 后应看到 file_b.txt");
    let blob_id = a_file_b
        .unwrap()
        .node
        .blob_id
        .expect("file_b.txt 应有 blob_id");
    let blob = client::db::blobs::find_by_id(&env.client_pool, blob_id)
        .await
        .unwrap();
    assert!(
        blob.is_some(),
        "A 增量 pull 后应持有 file_b.txt 的 blob 元数据"
    );

    // B 增量 pull → 应获得 file_a 的 blob 元数据
    client::sync::incremental_pull(&b.pool, &b.cache, &b.tree, &env.server_url, &b.broadcaster)
        .await
        .unwrap();

    let b_nodes = client::db::nodes::list_all(&b.pool).await.unwrap();
    let b_file_a = b_nodes.iter().find(|n| n.node.name == "file_a.txt");
    assert!(b_file_a.is_some(), "B 增量 pull 后应看到 file_a.txt");
    let blob_id = b_file_a
        .unwrap()
        .node
        .blob_id
        .expect("file_a.txt 应有 blob_id");
    let blob = client::db::blobs::find_by_id(&b.pool, blob_id)
        .await
        .unwrap();
    assert!(
        blob.is_some(),
        "B 增量 pull 后应持有 file_a.txt 的 blob 元数据"
    );
}

/// 连续多次增量 pull，确保每批 blobs 都被正确保存
#[tokio::test]
async fn test_multiple_incremental_pulls_accumulate_blobs() {
    let env = setup().await;

    let c0 = create_client().await;
    client::sync::bootstrap(
        &c0.pool,
        &c0.cache,
        &c0.tree,
        &env.server_url,
        &c0.broadcaster,
    )
    .await
    .unwrap();

    let (_, b1) = create_server_blob_node(&env, "batch1.txt", b"batch content 1", None).await;
    let (_, b2) = create_server_blob_node(&env, "batch2.txt", b"batch content 2", None).await;

    // C0 第一次增量 pull
    client::sync::incremental_pull(
        &c0.pool,
        &c0.cache,
        &c0.tree,
        &env.server_url,
        &c0.broadcaster,
    )
    .await
    .unwrap();

    let blob1 = client::db::blobs::find_by_id(&c0.pool, b1.id)
        .await
        .unwrap();
    let blob2 = client::db::blobs::find_by_id(&c0.pool, b2.id)
        .await
        .unwrap();
    assert!(blob1.is_some(), "第一次 pull 后应有 batch1 的 blob");
    assert!(blob2.is_some(), "第一次 pull 后应有 batch2 的 blob");

    let (_, b3) = create_server_blob_node(&env, "batch3.txt", b"batch content 3", None).await;

    // C0 第二次增量 pull
    client::sync::incremental_pull(
        &c0.pool,
        &c0.cache,
        &c0.tree,
        &env.server_url,
        &c0.broadcaster,
    )
    .await
    .unwrap();

    let blob3 = client::db::blobs::find_by_id(&c0.pool, b3.id)
        .await
        .unwrap();
    assert!(blob3.is_some(), "第二次 pull 后应有 batch3 的 blob");

    let blob1_again = client::db::blobs::find_by_id(&c0.pool, b1.id)
        .await
        .unwrap();
    let blob2_again = client::db::blobs::find_by_id(&c0.pool, b2.id)
        .await
        .unwrap();
    assert!(
        blob1_again.is_some(),
        "第二次 pull 后 batch1 的 blob 应仍然存在"
    );
    assert!(
        blob2_again.is_some(),
        "第二次 pull 后 batch2 的 blob 应仍然存在"
    );
}
