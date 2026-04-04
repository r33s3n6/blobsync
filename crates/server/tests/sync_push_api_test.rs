mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use chrono::Utc;
use domain::{
    MoveNodePayload, Node, NodeChangeKind, NodeId, NodeMetadataPatch, NodeType, PushOperation,
    PushOperationPayload, PushRequest, PushResponse, PushResultStatus, SortOrder,
};
use http_body_util::BodyExt;
use tower::ServiceExt;

use common::{ServerApiEnv, setup_api};

async fn push_ops(env: &ServerApiEnv, ops: Vec<PushOperation>) -> (StatusCode, PushResponse) {
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/sync/push")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&PushRequest { ops }).unwrap(),
        ))
        .unwrap();
    let resp = env.app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: PushResponse = serde_json::from_slice(&bytes).unwrap();
    (status, body)
}

async fn insert_folder(env: &ServerApiEnv, name: &str, parent_id: Option<NodeId>) -> Node {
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
    server::db::nodes::insert(&env.pool, &node).await.unwrap();
    node
}

async fn insert_file(env: &ServerApiEnv, name: &str, parent_id: Option<NodeId>) -> Node {
    let now = Utc::now();
    let node = Node {
        id: NodeId::new(),
        parent_id,
        name: name.to_string(),
        node_type: NodeType::File,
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
    server::db::nodes::insert(&env.pool, &node).await.unwrap();
    node
}

#[tokio::test]
async fn test_push_move_rejects_parent_not_folder() {
    let env = setup_api().await;
    let folder = insert_folder(&env, "folder", None).await;
    let file_parent = insert_file(&env, "target.txt", None).await;

    let (status, resp) = push_ops(
        &env,
        vec![PushOperation {
            op_id: "move-parent-not-folder".to_string(),
            node_id: folder.id,
            base_version: Some(folder.version),
            base_seq: None,
            payload: PushOperationPayload::Move(MoveNodePayload {
                new_parent_id: Some(file_parent.id),
            }),
        }],
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp.results.len(), 1);
    assert_eq!(resp.results[0].status, PushResultStatus::Rejected);
    assert_eq!(
        resp.results[0].error_code,
        Some(domain::PushErrorCode::ParentNotFolder)
    );
}

#[tokio::test]
async fn test_push_move_rejects_cycle_target() {
    let env = setup_api().await;
    let parent = insert_folder(&env, "parent", None).await;
    let child = insert_folder(&env, "child", Some(parent.id)).await;

    let (status, resp) = push_ops(
        &env,
        vec![PushOperation {
            op_id: "move-cycle".to_string(),
            node_id: parent.id,
            base_version: Some(parent.version),
            base_seq: None,
            payload: PushOperationPayload::Move(MoveNodePayload {
                new_parent_id: Some(child.id),
            }),
        }],
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp.results[0].status, PushResultStatus::Rejected);
    assert_eq!(resp.results[0].error_code, Some(domain::PushErrorCode::WouldCycle));
}

#[tokio::test]
async fn test_push_delete_conflicts_when_descendant_changed_after_base_seq() {
    let env = setup_api().await;
    let root = insert_folder(&env, "root", None).await;
    let child = insert_folder(&env, "child", Some(root.id)).await;
    let base_seq = server::db::nodes::latest_seq(&env.pool).await.unwrap();

    server::db::nodes::update_metadata(
        &env.pool,
        child.id,
        &NodeMetadataPatch {
            name: Some("child-updated".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
    )
    .await
    .unwrap();

    let (status, resp) = push_ops(
        &env,
        vec![PushOperation {
            op_id: "delete-stale".to_string(),
            node_id: root.id,
            base_version: Some(root.version),
            base_seq: Some(base_seq),
            payload: PushOperationPayload::Delete,
        }],
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp.results[0].status, PushResultStatus::Conflict);
    assert!(server::db::nodes::get_by_id(&env.pool, root.id)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn test_push_move_conflicts_when_descendant_changed_after_base_seq() {
    let env = setup_api().await;
    let root = insert_folder(&env, "root", None).await;
    let child = insert_folder(&env, "child", Some(root.id)).await;
    let target = insert_folder(&env, "target", None).await;
    let base_seq = server::db::nodes::latest_seq(&env.pool).await.unwrap();

    server::db::nodes::update_metadata(
        &env.pool,
        child.id,
        &NodeMetadataPatch {
            name: Some("child-updated".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
    )
    .await
    .unwrap();

    let (status, resp) = push_ops(
        &env,
        vec![PushOperation {
            op_id: "move-stale".to_string(),
            node_id: root.id,
            base_version: Some(root.version),
            base_seq: Some(base_seq),
            payload: PushOperationPayload::Move(MoveNodePayload {
                new_parent_id: Some(target.id),
            }),
        }],
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp.results[0].status, PushResultStatus::Conflict);

    let stored = server::db::nodes::get_by_id(&env.pool, root.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.parent_id, None);
}

#[tokio::test]
async fn test_subtree_changed_since_ignores_unrelated_subtree_updates() {
    let env = setup_api().await;
    let root = insert_folder(&env, "root", None).await;
    let _child = insert_folder(&env, "child", Some(root.id)).await;
    let other = insert_folder(&env, "other", None).await;
    let base_seq = server::db::nodes::latest_seq(&env.pool).await.unwrap();

    server::db::nodes::update_metadata(
        &env.pool,
        other.id,
        &NodeMetadataPatch {
            name: Some("other-updated".to_string()),
            remark: None,
            tags: None,
            rating: None,
            sort_order: None,
        },
    )
    .await
    .unwrap();

    assert!(!server::db::nodes::subtree_changed_since(&env.pool, root.id, base_seq)
        .await
        .unwrap());
}