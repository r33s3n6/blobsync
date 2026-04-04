use chrono::Utc;
use domain::{BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, SyncStatus};
use tempfile::TempDir;

use client::cache::BlobCache;
use client::db::nodes::ClientNode;
use client::tree::{BlobInfo, MoveValidation, NodeTree};

fn folder(id: NodeId, parent_id: Option<NodeId>, name: &str, pin_level: CacheTier) -> ClientNode {
    ClientNode {
        node: Node {
            id,
            parent_id,
            name: name.to_string(),
            node_type: NodeType::Folder,
            blob_id: None,
            sort_order: SortOrder::NameAsc,
            remark: None,
            tags: vec![],
            rating: None,
            version: 1,
            deleted: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        },
        sync_status: SyncStatus::Synced,
        content_tier: CacheTier::None,
        pin_level,
        effective_pin: CacheTier::None,
        pin_satisfied: false,
        has_thumbnail: false,
        cover_blob_id: None,
    }
}

fn file(
    id: NodeId,
    parent_id: Option<NodeId>,
    name: &str,
    blob_id: BlobId,
    pin_level: CacheTier,
) -> ClientNode {
    ClientNode {
        node: Node {
            id,
            parent_id,
            name: name.to_string(),
            node_type: NodeType::File,
            blob_id: Some(blob_id),
            sort_order: SortOrder::NameAsc,
            remark: None,
            tags: vec![],
            rating: None,
            version: 1,
            deleted: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        },
        sync_status: SyncStatus::Synced,
        content_tier: CacheTier::None,
        pin_level,
        effective_pin: CacheTier::None,
        pin_satisfied: false,
        has_thumbnail: false,
        cover_blob_id: None,
    }
}

async fn new_cache() -> (TempDir, BlobCache) {
    let dir = tempfile::tempdir().unwrap();
    let cache = BlobCache::new(dir.path().join("cache"));
    cache.ensure_dirs().await.unwrap();
    (dir, cache)
}

#[tokio::test]
async fn max_effective_pin_by_blob_uses_tree_index() {
    let tree = NodeTree::new();
    let shared_blob = BlobId::new();

    let folder_full = folder(NodeId::new(), None, "full", CacheTier::Full);
    let folder_resampled = folder(NodeId::new(), None, "resampled", CacheTier::Resampled);
    let file_a = file(
        NodeId::new(),
        Some(folder_full.node.id),
        "a.jpg",
        shared_blob,
        CacheTier::None,
    );
    let file_b = file(
        NodeId::new(),
        Some(folder_resampled.node.id),
        "b.jpg",
        shared_blob,
        CacheTier::None,
    );

    tree.load(
        vec![folder_full, folder_resampled, file_a, file_b],
        vec![(
            shared_blob,
            BlobInfo {
                content_hash: "shared-hash".to_string(),
                mime: "image/jpeg".to_string(),
            },
        )],
    )
    .await;

    assert_eq!(tree.max_effective_pin_by_blob(shared_blob).await, CacheTier::Full);
}

#[tokio::test]
async fn list_children_for_parent_uses_parent_sort_and_reports_missing_parent() {
    let tree = NodeTree::new();
    let (_dir, cache) = new_cache().await;

    let parent = folder(NodeId::new(), None, "parent", CacheTier::None);
    let zebra = folder(NodeId::new(), Some(parent.node.id), "Zebra", CacheTier::None);
    let apple = folder(NodeId::new(), Some(parent.node.id), "Apple", CacheTier::None);
    let mango = folder(NodeId::new(), Some(parent.node.id), "Mango", CacheTier::None);

    tree.load(vec![parent.clone(), zebra, apple, mango], vec![]).await;

    let children = tree
        .list_children_for_parent(parent.node.id, &cache)
        .await
        .unwrap();
    let names: Vec<&str> = children.iter().map(|node| node.node.name.as_str()).collect();
    assert_eq!(names, vec!["Apple", "Mango", "Zebra"]);
    assert!(tree
        .list_children_for_parent(NodeId::new(), &cache)
        .await
        .is_none());
}

#[tokio::test]
async fn validate_move_target_checks_cycle_and_parent_constraints_inside_tree() {
    let tree = NodeTree::new();
    let parent = folder(NodeId::new(), None, "parent", CacheTier::None);
    let child = folder(
        NodeId::new(),
        Some(parent.node.id),
        "child",
        CacheTier::None,
    );
    let file_target = file(
        NodeId::new(),
        None,
        "file.jpg",
        BlobId::new(),
        CacheTier::None,
    );

    tree.load(
        vec![parent.clone(), child.clone(), file_target.clone()],
        vec![(
            file_target.node.blob_id.unwrap(),
            BlobInfo {
                content_hash: "file-hash".to_string(),
                mime: "image/jpeg".to_string(),
            },
        )],
    )
    .await;

    assert_eq!(
        tree.validate_move_target(parent.node.id, Some(parent.node.id))
            .await,
        MoveValidation::SelfTarget
    );
    assert_eq!(
        tree.validate_move_target(parent.node.id, Some(child.node.id))
            .await,
        MoveValidation::DescendantTarget
    );
    assert_eq!(
        tree.validate_move_target(parent.node.id, Some(file_target.node.id))
            .await,
        MoveValidation::ParentIsFile
    );
    assert_eq!(
        tree.validate_move_target(NodeId::new(), None).await,
        MoveValidation::NodeMissing
    );
    assert_eq!(
        tree.validate_move_target(parent.node.id, Some(NodeId::new()))
            .await,
        MoveValidation::ParentMissing
    );
    assert_eq!(
        tree.validate_move_target(child.node.id, None).await,
        MoveValidation::Valid
    );
}

#[tokio::test]
async fn remove_clears_entire_subtree_and_blob_index() {
    let tree = NodeTree::new();
    let blob_id = BlobId::new();
    let root = folder(NodeId::new(), None, "root", CacheTier::Full);
    let child = folder(NodeId::new(), Some(root.node.id), "child", CacheTier::None);
    let grandchild = file(
        NodeId::new(),
        Some(child.node.id),
        "grandchild.jpg",
        blob_id,
        CacheTier::None,
    );

    tree.load(
        vec![root.clone(), child.clone(), grandchild.clone()],
        vec![(
            blob_id,
            BlobInfo {
                content_hash: "grandchild-hash".to_string(),
                mime: "image/jpeg".to_string(),
            },
        )],
    )
    .await;

    tree.remove(root.node.id).await;

    assert!(tree.get_node_snapshot(root.node.id).await.is_none());
    assert!(tree.get_node_snapshot(child.node.id).await.is_none());
    assert!(tree.get_node_snapshot(grandchild.node.id).await.is_none());
    assert_eq!(tree.max_effective_pin_by_blob(blob_id).await, CacheTier::None);
}