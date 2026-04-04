mod common;

use client::pin_download::PinDownloadState;
use client::services::nodes::{self, CreateNodeInput};
use client::ws::{Broadcaster, WsEvent};
use client::{AppState, sync};
use common::setup;
use domain::{NodeMetadataPatch, NodeType};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Duration, timeout};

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

async fn next_event(rx: &mut tokio::sync::broadcast::Receiver<String>) -> Value {
    let json = timeout(Duration::from_secs(1), rx.recv())
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&json).unwrap()
}

#[tokio::test]
async fn test_broadcaster_lagged_receiver_reports_error() {
    let broadcaster = Broadcaster::new();
    let mut rx = broadcaster.subscribe();

    for idx in 0..300 {
        broadcaster.send(WsEvent::NodesChanged {
            node_ids: vec![idx.to_string()],
        });
    }

    let err = rx.recv().await.unwrap_err();
    assert!(matches!(err, RecvError::Lagged(skipped) if skipped > 0));
}

#[tokio::test]
async fn test_bootstrap_emits_sync_completed_event() {
    let env = setup().await;
    let mut rx = env.broadcaster.subscribe();

    sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &env.broadcaster,
    )
    .await
    .unwrap();

    let event = next_event(&mut rx).await;
    assert_eq!(event["type"], "SyncCompleted");
}

#[tokio::test]
async fn test_nodes_service_emits_nodes_changed_with_node_id() {
    let env = setup().await;
    let state = build_state(&env);
    let mut rx = state.broadcaster.subscribe();

    let created = nodes::create_node(
        &state,
        CreateNodeInput {
            parent_id: None,
            name: "event-node".to_string(),
            node_type: NodeType::Folder,
        },
    )
    .await
    .ok()
    .expect("创建节点应广播 NodesChanged");
    let created_event = next_event(&mut rx).await;
    assert_eq!(created_event["type"], "NodesChanged");
    assert_eq!(created_event["data"]["node_ids"][0], created.node.id.to_string());

    nodes::update_node(
        &state,
        created.node.id,
        NodeMetadataPatch {
            name: Some("renamed-event-node".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
    )
    .await
    .ok()
    .expect("更新节点应广播 NodesChanged");
    let updated_event = next_event(&mut rx).await;
    assert_eq!(updated_event["type"], "NodesChanged");
    assert_eq!(updated_event["data"]["node_ids"][0], created.node.id.to_string());

    nodes::delete_node(&state, created.node.id)
        .await
        .ok()
        .expect("删除节点应广播 NodesChanged");
    let deleted_event = next_event(&mut rx).await;
    assert_eq!(deleted_event["type"], "NodesChanged");
    assert_eq!(deleted_event["data"]["node_ids"][0], created.node.id.to_string());
}