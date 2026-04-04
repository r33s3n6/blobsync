mod common;

use chrono::Utc;

use client::db;
use client::pin_download::PinDownloadState;
use common::setup;
use domain::{BlobFact, BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, SyncStatus};
use serde_json::Value;
use tokio::time::{Duration, timeout};

async fn reload_tree(env: &common::TestEnv) {
    let nodes = db::nodes::list_all(&env.client_pool).await.unwrap();
    let blobs = db::blobs::list_all_for_tree(&env.client_pool)
        .await
        .unwrap();
    env.client_tree.load(nodes, blobs).await;
}

async fn next_event(rx: &mut tokio::sync::broadcast::Receiver<String>) -> Value {
    let json = timeout(Duration::from_secs(1), rx.recv())
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&json).unwrap()
}

#[tokio::test]
async fn test_trigger_pin_download_keeps_pending_after_network_failure() {
    let env = setup().await;
    let blob = BlobFact {
        id: BlobId::new(),
        content_hash: client::cache::BlobCache::hash(b"remote-only"),
        size_bytes: 11,
        mime: "text/plain".to_string(),
        ext: "txt".to_string(),
        created_at: Utc::now(),
    };
    db::blobs::insert(&env.client_pool, &blob).await.unwrap();

    let now = Utc::now();
    let node = Node {
        id: NodeId::new(),
        parent_id: None,
        name: "remote.txt".to_string(),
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
    db::nodes::insert(&env.client_pool, &node, SyncStatus::Synced)
        .await
        .unwrap();
    db::nodes::set_pin_level(&env.client_pool, node.id, CacheTier::Full)
        .await
        .unwrap();
    reload_tree(&env).await;

    let pin_state = PinDownloadState::new();
    let mut rx = env.broadcaster.subscribe();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        "http://127.0.0.1:1",
        &pin_state,
        &env.broadcaster,
    )
    .await;

    assert_eq!(pin_state.pending_count(), 1);
    assert!(!pin_state.is_active());
    assert!(!env.client_cache.has_blob(&blob.content_hash).await);

    let started = next_event(&mut rx).await;
    assert_eq!(started["type"], "PinProgress");
    assert_eq!(started["data"]["pending"], 1);
    assert_eq!(started["data"]["active"], true);

    let ended = next_event(&mut rx).await;
    assert_eq!(ended["type"], "PinProgress");
    assert_eq!(ended["data"]["pending"], 1);
    assert_eq!(ended["data"]["active"], false);
}