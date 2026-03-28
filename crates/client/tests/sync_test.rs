use std::net::SocketAddr;

use domain::{Node, NodeType, SortOrder};
use tempfile::TempDir;
use tokio::net::TcpListener;

// ---- 辅助：启动真实服务端 ----

struct TestEnv {
    server_url: String,
    server_pool: sqlx::SqlitePool,
    client_pool: sqlx::SqlitePool,
    client_cache: client::cache::BlobCache,
    client_tree: client::tree::NodeTree,
    _server_dir: TempDir,
    _client_dir: TempDir,
}

async fn setup() -> TestEnv {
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
        _server_dir: server_dir,
        _client_dir: client_dir,
    }
}

/// 在服务端创建文件夹
async fn create_server_folder(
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
    server::db::nodes::insert(&pool, &node).await.unwrap();
    node
}

// ---- 测试 ----

/// bootstrap：空服务端 → 空客户端
#[tokio::test]
async fn test_bootstrap_empty() {
    let env = setup().await;
    let summary = client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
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

    // 服务端创建一些节点
    let root = create_server_folder(&env.server_pool, "Root", None).await;
    let _child = create_server_folder(&env.server_pool, "Child", Some(root.id)).await;

    let summary = client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();
    assert_eq!(summary.synced_nodes, 2);

    // 客户端能查到这些节点
    let roots = client::db::nodes::list_roots(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].node.name, "Root");

    let children = client::db::nodes::list_children(&env.client_pool, root.id)
        .await
        .unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].node.name, "Child");
}

/// bootstrap 写入同步游标，后续 incremental_pull 能正常工作
#[tokio::test]
async fn test_incremental_pull_after_bootstrap() {
    let env = setup().await;

    // 先 bootstrap 一个空数据库
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 服务端创建新节点（bootstrap 之后）
    let _root = create_server_folder(&env.server_pool, "NewFolder", None).await;

    // 增量同步
    let summary = client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();
    assert!(summary.synced_nodes >= 1);

    // 客户端能查到
    let roots = client::db::nodes::list_roots(&env.client_pool)
        .await
        .unwrap();
    assert!(roots.iter().any(|n| n.node.name == "NewFolder"));
}

/// 增量同步检测删除
#[tokio::test]
async fn test_incremental_detects_delete() {
    let env = setup().await;

    let folder = create_server_folder(&env.server_pool, "WillDelete", None).await;

    // bootstrap 同步下来
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    let roots = client::db::nodes::list_roots(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(roots.len(), 1);

    // 服务端删除
    server::db::nodes::soft_delete(&env.server_pool, folder.id)
        .await
        .unwrap();

    // 增量同步
    client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 已删除节点不再出现在 roots
    let roots = client::db::nodes::list_roots(&env.client_pool)
        .await
        .unwrap();
    assert!(roots.is_empty());
}

/// full_sync = push + pull
#[tokio::test]
async fn test_full_sync() {
    let env = setup().await;

    // bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 服务端新增
    create_server_folder(&env.server_pool, "ServerSide", None).await;

    // full_sync
    let summary = client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();
    assert!(summary.synced_nodes >= 1);

    let roots = client::db::nodes::list_roots(&env.client_pool)
        .await
        .unwrap();
    assert!(roots.iter().any(|n| n.node.name == "ServerSide"));
}

/// push 本地创建的节点到服务端
#[tokio::test]
async fn test_push_create() {
    let env = setup().await;

    // bootstrap（空）
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 客户端创建一个节点
    let now = chrono::Utc::now();
    let node = Node {
        id: domain::NodeId::new(),
        parent_id: None,
        name: "ClientFolder".to_string(),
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

    // 记录 pending op
    client::db::ops::add(
        &env.client_pool,
        &node.id.to_string(),
        0,
        &serde_json::to_string(&node).unwrap(),
        None,
    )
    .await
    .unwrap();

    // push
    let pushed = client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();
    assert_eq!(pushed, 1);

    // 验证服务端有这个节点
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

    // 服务端创建一个节点
    let folder = create_server_folder(&env.server_pool, "ToDelete", None).await;

    // 客户端 bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 客户端删除 + 记录 pending op
    client::db::nodes::soft_delete(&env.client_pool, folder.id)
        .await
        .unwrap();
    client::db::ops::add(&env.client_pool, &folder.id.to_string(), 2, "{}", None)
        .await
        .unwrap();

    // push
    let pushed = client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();
    assert_eq!(pushed, 1);

    // 验证服务端标记为删除
    let server_node = server::db::nodes::get_by_id(&env.server_pool, folder.id)
        .await
        .unwrap();
    assert!(server_node.is_none()); // get_by_id 不返回已删除的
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

    // 执行两次 bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 只有一个节点，不会重复
    let roots = client::db::nodes::list_roots(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(roots.len(), 1);
}

/// 带 blob 的导入 → push → 服务端可见
#[tokio::test]
async fn test_import_with_blob() {
    let env = setup().await;

    // bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 创建临时目录和文件
    let import_dir = tempfile::tempdir().unwrap();
    let file_path = import_dir.path().join("test.txt");
    tokio::fs::write(&file_path, b"hello world").await.unwrap();

    // 导入（单文件目录）
    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        import_dir.path(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].name, "test.txt");

    // 验证 blob 已缓存
    let blob_id = created[0].blob_id.unwrap();
    let cache_info = client::db::blobs::get_cache_info(&env.client_pool, blob_id)
        .await
        .unwrap();
    assert!(cache_info.is_some());
    assert!(cache_info.unwrap().has_original);
}

/// 导入会为每个节点生成 pending_op
#[tokio::test]
async fn test_import_queues_pending_ops() {
    let env = setup().await;

    let import_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(import_dir.path().join("subdir")).unwrap();
    std::fs::write(import_dir.path().join("a.txt"), b"hello").unwrap();
    std::fs::write(import_dir.path().join("subdir/b.txt"), b"world").unwrap();

    client::import::import_directory(&env.client_pool, &env.client_cache, import_dir.path(), None)
        .await
        .unwrap();

    // 应有 3 个 pending_ops（1 subdir + 2 files）
    let pending_count = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(
        pending_count, 3,
        "导入 1 个目录和 2 个文件应各产生 1 个 pending_op"
    );
}

/// 核心 bug 场景：导入后修改元数据，再同步 → 不得出现 "node not found"
#[tokio::test]
async fn test_import_update_then_sync() {
    let env = setup().await;

    // bootstrap 空服务端
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 导入一个文件
    let import_dir = tempfile::tempdir().unwrap();
    std::fs::write(import_dir.path().join("photo.txt"), b"image data").unwrap();
    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        import_dir.path(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(created.len(), 1);
    let node_id = created[0].id;

    // 修改评分（产生 UPDATE op）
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

    // full_sync → blob 上传 → CREATE op → UPDATE op，均不应失败
    let summary = client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 所有 ops 应已成功，pending_ops 应为 0
    let pending = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(
        pending, 0,
        "全部 ops 应已推送成功，summary.pending_ops={}",
        summary.pending_ops
    );

    // 服务端应有该节点
    let server_node = server::db::nodes::get_by_id(&env.server_pool, node_id)
        .await
        .unwrap();
    assert!(server_node.is_some(), "服务端应已有该节点");
}

/// 导入后 full_sync：blob 上传到服务端，服务端可通过 blob_id 下载
#[tokio::test]
async fn test_import_then_full_sync_blob_accessible() {
    let env = setup().await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    let import_dir = tempfile::tempdir().unwrap();
    let file_content = b"file content for upload test";
    std::fs::write(import_dir.path().join("upload_me.txt"), file_content).unwrap();

    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        import_dir.path(),
        None,
    )
    .await
    .unwrap();
    let blob_id = created[0].blob_id.unwrap();

    // 确认 needs_upload=1
    let needs = client::db::blobs::list_needs_upload(&env.client_pool)
        .await
        .unwrap();
    assert!(!needs.is_empty(), "应有待上传的 blob");
    assert!(needs.iter().any(|(id, _, _)| *id == blob_id));

    // full_sync：push_blobs → push_changes → pull
    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 服务端 blob 已入库
    let server_blob = server::db::blobs::find_by_id(&env.server_pool, blob_id)
        .await
        .unwrap();
    assert!(server_blob.is_some(), "服务端应有该 blob");

    // needs_upload 已清零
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
    )
    .await
    .unwrap();

    // 目录结构：parent/child.txt
    let import_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(import_dir.path().join("parent")).unwrap();
    std::fs::write(import_dir.path().join("parent/child.txt"), b"nested").unwrap();

    client::import::import_directory(&env.client_pool, &env.client_cache, import_dir.path(), None)
        .await
        .unwrap();

    // full_sync
    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 服务端应有 "parent" 文件夹
    let server_roots = server::db::nodes::list_roots(&env.server_pool)
        .await
        .unwrap();
    let parent_folder = server_roots.iter().find(|n| n.name == "parent");
    assert!(parent_folder.is_some(), "服务端应有 parent 文件夹");

    // 服务端 parent 下应有 child.txt
    let children = server::db::nodes::list_children(&env.server_pool, parent_folder.unwrap().id)
        .await
        .unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].name, "child.txt");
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

    // 模拟重试：再次加入同一 CREATE op（服务端已有）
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

    // 服务端只有一个该节点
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

// ---- 同步状态回写 & 多客户端 & pin_level 相关测试 ----

/// push 成功后节点 sync_status 应变为 Synced
#[tokio::test]
async fn test_push_updates_sync_status_to_synced() {
    let env = setup().await;

    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 客户端创建节点
    let now = chrono::Utc::now();
    let node = Node {
        id: domain::NodeId::new(),
        parent_id: None,
        name: "WillBeSynced".to_string(),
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

    // push 前：状态应为 LocalOnly
    let before = client::db::nodes::get_by_id(&env.client_pool, node.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.sync_status, domain::SyncStatus::LocalOnly);

    // push
    client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();

    // push 后：状态应变为 Synced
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

/// 删除节点 push 后，sync_status 应变为 Synced（soft_delete 行仍存在于 DB）
#[tokio::test]
async fn test_push_delete_updates_sync_status() {
    let env = setup().await;

    // 服务端创建节点 → 客户端 bootstrap
    let folder = create_server_folder(&env.server_pool, "DeleteMe", None).await;
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 客户端删除（产生 PendingDelete 状态）
    client::db::nodes::soft_delete(&env.client_pool, folder.id)
        .await
        .unwrap();
    client::db::ops::add(&env.client_pool, &folder.id.to_string(), 2, "{}", None)
        .await
        .unwrap();

    // push
    client::sync::push_changes(&env.client_pool, &env.server_url)
        .await
        .unwrap();

    // 验证：虽然 get_by_id 不返回 deleted 节点，但 DB 行的 sync_status 应为 Synced(0)
    // 通过直接查询 DB 验证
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

/// 两客户端同步：A 导入 → A push → B bootstrap → B 可见
#[tokio::test]
async fn test_two_client_sync() {
    let env = setup().await;

    // 客户端 A bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 客户端 A 导入文件
    let import_dir = tempfile::tempdir().unwrap();
    std::fs::write(import_dir.path().join("shared.txt"), b"shared content").unwrap();
    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        import_dir.path(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(created.len(), 1);

    // 客户端 A full_sync（push blob + push node）
    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 创建客户端 B（新 DB + 新 cache，同一服务端）
    let client_b_dir = tempfile::tempdir().unwrap();
    let client_b_db_path = client_b_dir.path().join("client_b.db");
    let client_b_pool = client::db::create_pool(client_b_db_path.to_str().unwrap())
        .await
        .unwrap();
    client::db::migrate(&client_b_pool).await.unwrap();
    let client_b_cache = client::cache::BlobCache::new(client_b_dir.path().join("cache"));
    client_b_cache.ensure_dirs().await.unwrap();
    let client_b_tree = client::tree::NodeTree::new();

    // 客户端 B bootstrap
    let summary_b = client::sync::bootstrap(
        &client_b_pool,
        &client_b_cache,
        &client_b_tree,
        &env.server_url,
    )
    .await
    .unwrap();
    assert!(
        summary_b.synced_nodes >= 1,
        "客户端 B 应同步到客户端 A 创建的节点"
    );

    // 验证客户端 B 能看到 shared.txt
    let b_roots = client::db::nodes::list_roots(&client_b_pool).await.unwrap();
    assert!(
        b_roots.iter().any(|n| n.node.name == "shared.txt"),
        "客户端 B 应能查看到 shared.txt"
    );

    // 验证 B 的节点状态为 Synced（从服务端同步来的）
    let b_node = b_roots
        .iter()
        .find(|n| n.node.name == "shared.txt")
        .unwrap();
    assert_eq!(b_node.sync_status, domain::SyncStatus::Synced);
    // 从服务端同步来的，pin_level 默认为 None
    assert_eq!(b_node.pin_level, domain::CacheTier::None);
}

/// 服务端更新节点后，客户端增量同步能看到更新
#[tokio::test]
async fn test_server_update_syncs_to_client() {
    let env = setup().await;

    // 服务端创建节点
    let folder = create_server_folder(&env.server_pool, "Original", None).await;

    // 客户端 bootstrap
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 验证初始名称
    let before = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.node.name, "Original");

    // 服务端修改节点名称（直接更新 DB + 插入 change_log）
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

    // 增量同步
    client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 客户端应看到新名称
    let after = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.node.name, "Renamed", "增量同步应更新节点名称");
}

/// 本地修改 pin_level 不产生 pending_op，也不影响 sync_status
#[tokio::test]
async fn test_pin_level_is_local_only() {
    let env = setup().await;

    // 服务端创建节点 → 客户端 bootstrap
    let folder = create_server_folder(&env.server_pool, "PinTest", None).await;
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 初始状态应为 Synced, CacheTier::None
    let before = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before.sync_status, domain::SyncStatus::Synced);
    assert_eq!(before.pin_level, domain::CacheTier::None);

    // 修改 pin_level
    client::db::nodes::set_pin_level(&env.client_pool, folder.id, domain::CacheTier::Full)
        .await
        .unwrap();

    // pin_level 已变更
    let after = client::db::nodes::get_by_id(&env.client_pool, folder.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.pin_level, domain::CacheTier::Full);

    // sync_status 不应改变（pin_level 是纯本地策略）
    assert_eq!(
        after.sync_status,
        domain::SyncStatus::Synced,
        "修改 pin_level 不应改变 sync_status"
    );

    // pending_ops 应为 0
    let pending = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(pending, 0, "修改 pin_level 不应产生 pending_op");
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
    )
    .await
    .unwrap();

    // 导入多个文件
    let import_dir = tempfile::tempdir().unwrap();
    std::fs::write(import_dir.path().join("a.txt"), b"aaa").unwrap();
    std::fs::write(import_dir.path().join("b.txt"), b"bbb").unwrap();
    std::fs::write(import_dir.path().join("c.txt"), b"ccc").unwrap();

    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        import_dir.path(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(created.len(), 3);

    // 验证导入后都是 LocalOnly
    for node in &created {
        let cn = client::db::nodes::get_by_id(&env.client_pool, node.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cn.sync_status, domain::SyncStatus::LocalOnly);
    }

    // full_sync
    client::sync::full_sync(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();

    // 所有节点应变为 Synced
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

    // pending_ops 应为 0
    let pending = client::db::ops::pending_count(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(pending, 0);
}
