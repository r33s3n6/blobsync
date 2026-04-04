mod common;

use chrono::Utc;

use client::pin_download::PinDownloadState;
use client::services::nodes::{self, CreateNodeInput, MoveNodeInput};
use client::{AppState, db};
use common::setup;
use domain::{CacheTier, Node, NodeId, NodeMetadataPatch, NodeType, SortOrder, SyncStatus};

fn build_state(env: &common::TestEnv) -> AppState {
    AppState {
        db: env.client_pool.clone(),
        cache: env.client_cache.clone(),
        tree: env.client_tree.clone(),
        server_url: None,
        pin_state: PinDownloadState::new(),
        broadcaster: env.broadcaster.clone(),
    }
}

async fn reload_tree(env: &common::TestEnv) {
    let nodes = db::nodes::list_all(&env.client_pool).await.unwrap();
    let blobs = db::blobs::list_all_for_tree(&env.client_pool)
        .await
        .unwrap();
    env.client_tree.load(nodes, blobs).await;
}

async fn insert_conflict_folder(
    env: &common::TestEnv,
    name: &str,
    parent_id: Option<NodeId>,
) -> Node {
    let now = Utc::now();
    let node = Node {
        id: NodeId::new(),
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
    db::nodes::insert_conflict_copy(&env.client_pool, &node)
        .await
        .unwrap();
    reload_tree(env).await;
    node
}

async fn insert_synced_folder(
    env: &common::TestEnv,
    name: &str,
    parent_id: Option<NodeId>,
) -> Node {
    let now = Utc::now();
    let node = Node {
        id: NodeId::new(),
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
    db::nodes::insert(&env.client_pool, &node, SyncStatus::Synced)
        .await
        .unwrap();
    reload_tree(env).await;
    node
}

#[tokio::test]
async fn test_create_node_under_conflict_parent_stays_conflict_local_and_skips_pending() {
    let env = setup().await;
    let state = build_state(&env);
    let parent = insert_conflict_folder(&env, "conflict-parent", None).await;

    let created = nodes::create_node(
        &state,
        CreateNodeInput {
            parent_id: Some(parent.id),
            name: "local-child".to_string(),
            node_type: NodeType::Folder,
        },
    )
    .await
    .ok()
    .expect("在 ConflictLocal 父节点下创建节点应成功");

    assert_eq!(created.sync_status, SyncStatus::ConflictLocal);
    assert_eq!(created.pin_level, CacheTier::Full);
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 0);

    let stored = db::nodes::get_by_id(&env.client_pool, created.node.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.sync_status, SyncStatus::ConflictLocal);
    assert_eq!(stored.pin_level, CacheTier::Full);
}

#[tokio::test]
async fn test_create_local_folder_defaults_to_full_pin() {
    let env = setup().await;
    let state = build_state(&env);

    let created = nodes::create_node(
        &state,
        CreateNodeInput {
            parent_id: None,
            name: "local-root".to_string(),
            node_type: NodeType::Folder,
        },
    )
    .await
    .ok()
    .expect("创建本地文件夹应成功");

    assert_eq!(created.sync_status, SyncStatus::LocalOnly);
    assert_eq!(created.pin_level, CacheTier::Full);
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 1);

    let stored = db::nodes::get_by_id(&env.client_pool, created.node.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.pin_level, CacheTier::Full);

    let enriched = state
        .tree
        .get_by_id(created.node.id, &env.client_cache)
        .await
        .expect("内存树里应能读取刚创建的文件夹");
    assert_eq!(enriched.effective_pin, CacheTier::Full);
}

#[tokio::test]
async fn test_conflict_local_update_move_delete_do_not_enqueue_pending() {
    let env = setup().await;
    let state = build_state(&env);
    let conflict_node = insert_conflict_folder(&env, "conflict-node", None).await;
    let target_parent = insert_synced_folder(&env, "synced-parent", None).await;

    let updated = nodes::update_node(
        &state,
        conflict_node.id,
        NodeMetadataPatch {
            name: Some("renamed-conflict".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
    )
    .await
    .ok()
    .expect("更新 ConflictLocal 节点应成功");
    assert_eq!(updated.sync_status, SyncStatus::ConflictLocal);
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 0);

    nodes::move_node(
        &state,
        conflict_node.id,
        MoveNodeInput {
            new_parent_id: Some(target_parent.id),
        },
    )
    .await
    .ok()
    .expect("移动 ConflictLocal 节点应成功");
    let moved = db::nodes::get_by_id(&env.client_pool, conflict_node.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(moved.node.parent_id, Some(target_parent.id));
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 0);

    let affected = nodes::delete_node(&state, conflict_node.id)
        .await
        .ok()
        .expect("删除 ConflictLocal 节点应成功");
    assert_eq!(affected, 1);
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 0);
    assert!(
        db::nodes::get_by_id(&env.client_pool, conflict_node.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        state
            .tree
            .get_node_snapshot(conflict_node.id)
            .await
            .is_none()
    );
}
