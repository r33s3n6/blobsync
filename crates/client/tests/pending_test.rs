mod common;

use chrono::Utc;

use client::{db, pending, sync};
use common::setup;
use domain::{
    Node, NodeChangeKind, NodeId, NodeMetadataPatch, NodeType, PushOperationPayload, SortOrder,
    SyncStatus,
};

fn sample_pending_op(op_type: NodeChangeKind, payload: String) -> db::ops::PendingOp {
    db::ops::PendingOp {
        op_id: "op-1".to_string(),
        entity_id: NodeId::new().to_string(),
        op_type,
        payload,
        base_version: None,
        base_seq: None,
        status: 0,
    }
}

fn sample_node(name: &str) -> Node {
    let now = Utc::now();
    Node {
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
    }
}

#[test]
fn test_to_push_operation_rejects_payload_kind_mismatch() {
    let payload = serde_json::to_string(&PushOperationPayload::Delete).unwrap();
    let pending = sample_pending_op(NodeChangeKind::Update, payload);

    let err = pending::to_push_operation(&pending).unwrap_err();
    assert!(err.to_string().contains("kind 与 payload 不一致"));
}

#[test]
fn test_to_push_operation_rejects_malformed_payload() {
    let pending = sample_pending_op(NodeChangeKind::Update, "{bad-json".to_string());

    let err = pending::to_push_operation(&pending).unwrap_err();
    assert!(err.to_string().contains("解析 pending op payload 失败"));
}

#[tokio::test]
async fn test_prune_resolved_clears_synced_and_missing_nodes() {
    let env = setup().await;
    let existing = sample_node("synced-node");
    db::nodes::insert(&env.client_pool, &existing, SyncStatus::Synced)
        .await
        .unwrap();

    let update_payload =
        serde_json::to_string(&PushOperationPayload::UpdateMetadata(NodeMetadataPatch {
            name: Some("renamed".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        }))
        .unwrap();
    db::ops::add(
        &env.client_pool,
        &existing.id.to_string(),
        NodeChangeKind::Update,
        &update_payload,
        Some(1),
        None,
    )
    .await
    .unwrap();

    let missing_id = NodeId::new();
    let delete_payload = serde_json::to_string(&PushOperationPayload::Delete).unwrap();
    db::ops::add(
        &env.client_pool,
        &missing_id.to_string(),
        NodeChangeKind::Delete,
        &delete_payload,
        Some(1),
        None,
    )
    .await
    .unwrap();

    let resolved = pending::prune_resolved(&env.client_pool).await.unwrap();
    assert_eq!(resolved, 2);
    assert_eq!(db::ops::pending_count(&env.client_pool).await.unwrap(), 0);
}

#[tokio::test]
async fn test_push_changes_returns_error_for_malformed_pending_payload() {
    let env = setup().await;
    db::ops::add(
        &env.client_pool,
        &NodeId::new().to_string(),
        NodeChangeKind::Update,
        "{broken-json",
        None,
        None,
    )
    .await
    .unwrap();

    let result = sync::push_changes(&env.client_pool, "http://127.0.0.1:1").await;
    assert!(result.is_err());
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("解析 pending op payload 失败")
    );
}
