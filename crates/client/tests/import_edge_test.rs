mod common;

use std::collections::HashSet;

use chrono::Utc;

use client::db;
use common::setup;
use domain::{Node, NodeId, NodeType, SortOrder};

async fn insert_conflict_parent(env: &common::TestEnv, name: &str) -> Node {
    let now = Utc::now();
    let node = Node {
        id: NodeId::new(),
        parent_id: None,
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
    db::nodes::insert_conflict_copy(&env.client_pool, &node)
        .await
        .unwrap();
    node
}

#[tokio::test]
async fn test_import_invalid_source_path_returns_error_without_side_effects() {
    let env = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("not-a-dir.txt");
    std::fs::write(&file_path, b"hello").unwrap();

    let result = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        &file_path,
        None,
    )
    .await;

    assert!(result.is_err());
    assert!(db::nodes::list_all(&env.client_pool).await.unwrap().is_empty());
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 0);
}

#[tokio::test]
async fn test_import_skips_hidden_and_empty_files() {
    let env = setup().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".hidden.txt"), b"secret").unwrap();
    std::fs::write(dir.path().join("empty.txt"), b"").unwrap();
    std::fs::write(dir.path().join("visible.txt"), b"content").unwrap();

    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        dir.path(),
        None,
    )
    .await
    .unwrap();

    assert_eq!(created.len(), 1);
    assert_eq!(created[0].name, "visible.txt");
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 1);

    let (blob_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM blobs")
        .fetch_one(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(blob_count, 1);
}

#[tokio::test]
async fn test_import_reuses_existing_blob_for_duplicate_content() {
    let env = setup().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"same-content").unwrap();
    std::fs::write(dir.path().join("b.txt"), b"same-content").unwrap();

    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        dir.path(),
        None,
    )
    .await
    .unwrap();

    assert_eq!(created.len(), 2);
    let blob_ids: HashSet<_> = created.iter().map(|node| node.blob_id.unwrap()).collect();
    assert_eq!(blob_ids.len(), 1, "相同内容应复用同一个 blob");

    let (blob_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM blobs")
        .fetch_one(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(blob_count, 1);

    let needs_upload = db::blobs::list_needs_upload(&env.client_pool)
        .await
        .unwrap();
    assert_eq!(needs_upload.len(), 1, "重复内容不应重复排队上传 blob");
}

#[tokio::test]
async fn test_import_into_conflict_parent_stays_conflict_local_and_skips_upload_queue() {
    let env = setup().await;
    let parent = insert_conflict_parent(&env, "conflict-root").await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("inside.txt"), b"local-only").unwrap();

    let created = client::import::import_directory(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.broadcaster,
        dir.path(),
        Some(parent.id),
    )
    .await
    .unwrap();

    assert_eq!(created.len(), 1);
    let stored = db::nodes::get_by_id(&env.client_pool, created[0].id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.sync_status, domain::SyncStatus::ConflictLocal);
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 0);
    assert!(db::blobs::list_needs_upload(&env.client_pool)
        .await
        .unwrap()
        .is_empty());
}