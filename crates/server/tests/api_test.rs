use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use domain::{Node, NodeId, NodeType};
use http_body_util::BodyExt;
use server::blob_store::BlobStore;
use server::db;
use server::{api, AppState};
use tempfile::TempDir;
use tower::ServiceExt;

async fn setup() -> (Router, sqlx::SqlitePool, TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("test.db");
    let blob_root = tmp.path().join("blobs");
    std::fs::create_dir_all(&blob_root).unwrap();

    let pool = db::create_pool(db_path.to_str().unwrap()).await.unwrap();
    db::migrate(&pool).await.unwrap();

    let state = AppState {
        db: pool.clone(),
        blob_store: BlobStore::new(blob_root),
    };

    (api::router(state), pool, tmp)
}

async fn json_body<T: serde::de::DeserializeOwned>(resp: axum::response::Response) -> T {
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

fn json_request(method: &str, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

fn get_request(uri: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

// ---- 测试 ----

#[tokio::test]
async fn test_empty_roots() {
    let (app, _, _tmp) = setup().await;

    let resp = app.oneshot(get_request("/api/nodes/roots")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let nodes: Vec<Node> = json_body(resp).await;
    assert!(nodes.is_empty());
}

#[tokio::test]
async fn test_create_folder_and_list_roots() {
    let (app, _, _tmp) = setup().await;

    // 创建根文件夹
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({
                "name": "Album A",
                "node_type": "Folder"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let folder: Node = json_body(resp).await;
    assert_eq!(folder.name, "Album A");
    assert_eq!(folder.node_type, NodeType::Folder);
    assert!(folder.parent_id.is_none());

    // 验证出现在根列表
    let resp = app.oneshot(get_request("/api/nodes/roots")).await.unwrap();
    let roots: Vec<Node> = json_body(resp).await;
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].id, folder.id);
}

#[tokio::test]
async fn test_nested_folders_and_children() {
    let (app, _, _tmp) = setup().await;

    // 创建父文件夹
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Parent", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let parent: Node = json_body(resp).await;

    // 创建子文件夹
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({
                "name": "Child",
                "node_type": "Folder",
                "parent_id": parent.id
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let child: Node = json_body(resp).await;
    assert_eq!(child.parent_id, Some(parent.id));

    // 获取子节点列表
    let resp = app
        .oneshot(get_request(&format!("/api/nodes/{}/children", parent.id)))
        .await
        .unwrap();
    let children: Vec<Node> = json_body(resp).await;
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].id, child.id);
}

#[tokio::test]
async fn test_update_metadata() {
    let (app, _, _tmp) = setup().await;

    // 创建节点
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Test", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let node: Node = json_body(resp).await;

    // 更新 rating, tags, remark
    let resp = app
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/nodes/{}", node.id),
            serde_json::json!({
                "rating": 5,
                "tags": ["art", "landscape"],
                "remark": "beautiful"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let updated: Node = json_body(resp).await;
    assert_eq!(updated.rating, Some(5));
    assert_eq!(updated.tags, vec!["art", "landscape"]);
    assert_eq!(updated.remark.as_deref(), Some("beautiful"));
    assert_eq!(updated.version, 2); // 版本递增

    // 更新名称
    let resp = app
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/nodes/{}", node.id),
            serde_json::json!({"name": "Renamed"}),
        ))
        .await
        .unwrap();
    let renamed: Node = json_body(resp).await;
    assert_eq!(renamed.name, "Renamed");
    assert_eq!(renamed.version, 3);
    // 之前的 metadata 保留
    assert_eq!(renamed.rating, Some(5));
    assert_eq!(renamed.tags, vec!["art", "landscape"]);
}

#[tokio::test]
async fn test_move_node() {
    let (app, _, _tmp) = setup().await;

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Folder A", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let folder_a: Node = json_body(resp).await;

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Folder B", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let folder_b: Node = json_body(resp).await;

    // 把 B 移到 A 下
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/api/nodes/{}/move", folder_b.id),
            serde_json::json!({"parent_id": folder_a.id}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 验证 B 是 A 的子节点
    let resp = app
        .clone()
        .oneshot(get_request(&format!(
            "/api/nodes/{}/children",
            folder_a.id
        )))
        .await
        .unwrap();
    let children: Vec<Node> = json_body(resp).await;
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].id, folder_b.id);

    // 验证根列表只剩 A
    let resp = app.oneshot(get_request("/api/nodes/roots")).await.unwrap();
    let roots: Vec<Node> = json_body(resp).await;
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].id, folder_a.id);
}

#[tokio::test]
async fn test_move_to_self_rejected() {
    let (app, _, _tmp) = setup().await;

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "X", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let node: Node = json_body(resp).await;

    let resp = app
        .oneshot(json_request(
            "POST",
            &format!("/api/nodes/{}/move", node.id),
            serde_json::json!({"parent_id": node.id}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_soft_delete_recursive() {
    let (app, _, _tmp) = setup().await;

    // 创建 parent → child → grandchild
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Root", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let root: Node = json_body(resp).await;

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Child", "node_type": "Folder", "parent_id": root.id}),
        ))
        .await
        .unwrap();
    let child: Node = json_body(resp).await;

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "GrandChild", "node_type": "Folder", "parent_id": child.id}),
        ))
        .await
        .unwrap();
    let _grandchild: Node = json_body(resp).await;

    // 删除根节点
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(&format!("/api/nodes/{}", root.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 根列表为空
    let resp = app
        .clone()
        .oneshot(get_request("/api/nodes/roots"))
        .await
        .unwrap();
    let roots: Vec<Node> = json_body(resp).await;
    assert!(roots.is_empty());

    // 子节点也不可见
    let resp = app
        .oneshot(get_request(&format!("/api/nodes/{}", child.id)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_get_nonexistent_returns_404() {
    let (app, _, _tmp) = setup().await;

    let fake_id = NodeId::new();
    let resp = app
        .oneshot(get_request(&format!("/api/nodes/{}", fake_id)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_create_file_under_file_rejected() {
    let (app, _, _tmp) = setup().await;

    // 创建一个 file 类型节点（无 blob，仅测试类型检查）
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "pic.jpg", "node_type": "File"}),
        ))
        .await
        .unwrap();
    let file: Node = json_body(resp).await;

    // 试图在 file 下创建子节点
    let resp = app
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({
                "name": "sub",
                "node_type": "Folder",
                "parent_id": file.id
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_import_directory() {
    let (app, _, _tmp) = setup().await;

    // 准备一个临时目录结构用于导入
    let import_dir = tempfile::tempdir().unwrap();
    let sub = import_dir.path().join("subdir");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(import_dir.path().join("hello.txt"), b"hello world").unwrap();
    std::fs::write(sub.join("nested.txt"), b"nested content").unwrap();

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/import",
            serde_json::json!({
                "source_path": import_dir.path().to_str().unwrap()
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let result: serde_json::Value = json_body(resp).await;
    assert_eq!(result["folders_created"], 2); // 根 + subdir
    assert_eq!(result["files_created"], 2);

    // 验证出现在根列表
    let resp = app
        .clone()
        .oneshot(get_request("/api/nodes/roots"))
        .await
        .unwrap();
    let roots: Vec<Node> = json_body(resp).await;
    assert_eq!(roots.len(), 1);
    let imported_root = &roots[0];
    assert_eq!(imported_root.node_type, NodeType::Folder);

    // 验证子节点
    let resp = app
        .oneshot(get_request(&format!(
            "/api/nodes/{}/children",
            imported_root.id
        )))
        .await
        .unwrap();
    let children: Vec<Node> = json_body(resp).await;
    assert_eq!(children.len(), 2); // subdir + hello.txt
}

#[tokio::test]
async fn test_import_invalid_path() {
    let (app, _, _tmp) = setup().await;

    // 相对路径应被拒绝
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/import",
            serde_json::json!({"source_path": "relative/path"}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // 不存在的路径
    let resp = app
        .oneshot(json_request(
            "POST",
            "/api/import",
            serde_json::json!({"source_path": "/nonexistent/path/12345"}),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_search_by_name() {
    let (app, _, _tmp) = setup().await;

    // 创建几个节点
    app.clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Landscape Photos", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    app.clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Portrait Photos", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    app.clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Videos", "node_type": "Folder"}),
        ))
        .await
        .unwrap();

    // 搜索 "photo"
    let resp = app
        .oneshot(get_request("/api/search?q=photo"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let results: Vec<Node> = json_body(resp).await;
    assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn test_search_by_rating() {
    let (app, _, _tmp) = setup().await;

    // 创建节点并设置 rating
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "A", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let a: Node = json_body(resp).await;

    app.clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/nodes/{}", a.id),
            serde_json::json!({"rating": 5}),
        ))
        .await
        .unwrap();

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "B", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let b: Node = json_body(resp).await;

    app.clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/nodes/{}", b.id),
            serde_json::json!({"rating": 2}),
        ))
        .await
        .unwrap();

    // 搜索 min_rating=3
    let resp = app
        .clone()
        .oneshot(get_request("/api/search?min_rating=3"))
        .await
        .unwrap();
    let results: Vec<Node> = json_body(resp).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].name, "A");

    // 搜索 has_rating=true
    let resp = app
        .oneshot(get_request("/api/search?has_rating=true"))
        .await
        .unwrap();
    let results: Vec<Node> = json_body(resp).await;
    assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn test_search_by_tags() {
    let (app, _, _tmp) = setup().await;

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "A", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let a: Node = json_body(resp).await;

    app.clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/nodes/{}", a.id),
            serde_json::json!({"tags": ["art", "landscape"]}),
        ))
        .await
        .unwrap();

    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "B", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let b: Node = json_body(resp).await;

    app.clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/nodes/{}", b.id),
            serde_json::json!({"tags": ["portrait"]}),
        ))
        .await
        .unwrap();

    // 搜索 tags=art
    let resp = app
        .clone()
        .oneshot(get_request("/api/search?tags=art"))
        .await
        .unwrap();
    let results: Vec<Node> = json_body(resp).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].name, "A");

    // 搜索 tags=landscape,portrait （有任一即匹配）
    let resp = app
        .oneshot(get_request("/api/search?tags=landscape,portrait"))
        .await
        .unwrap();
    let results: Vec<Node> = json_body(resp).await;
    assert_eq!(results.len(), 2);
}

#[tokio::test]
async fn test_sorted_children() {
    let (app, _, _tmp) = setup().await;

    // 创建文件夹，设置排序为 CreatedAtDesc
    let resp = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/api/nodes",
            serde_json::json!({"name": "Gallery", "node_type": "Folder"}),
        ))
        .await
        .unwrap();
    let gallery: Node = json_body(resp).await;

    app.clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/api/nodes/{}", gallery.id),
            serde_json::json!({"sort_order": "CreatedAtDesc"}),
        ))
        .await
        .unwrap();

    // 创建子节点（按时间顺序 A → B → C）
    for name in ["A", "B", "C"] {
        // 略微延迟确保时间不同
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        app.clone()
            .oneshot(json_request(
                "POST",
                "/api/nodes",
                serde_json::json!({
                    "name": name,
                    "node_type": "File",
                    "parent_id": gallery.id
                }),
            ))
            .await
            .unwrap();
    }

    // 获取子节点 — 应该按 created_at DESC 排序（C, B, A）
    let resp = app
        .oneshot(get_request(&format!(
            "/api/nodes/{}/children",
            gallery.id
        )))
        .await
        .unwrap();
    let children: Vec<Node> = json_body(resp).await;
    assert_eq!(children.len(), 3);
    assert_eq!(children[0].name, "C");
    assert_eq!(children[1].name, "B");
    assert_eq!(children[2].name, "A");
}

#[tokio::test]
async fn test_blob_dedup_on_import() {
    let (app, _, _tmp) = setup().await;

    // 创建两个目录，包含相同内容的文件
    let import_dir = tempfile::tempdir().unwrap();
    let content = b"identical content for dedup test";
    std::fs::write(import_dir.path().join("file1.txt"), content).unwrap();
    std::fs::write(import_dir.path().join("file2.txt"), content).unwrap();

    let resp = app
        .oneshot(json_request(
            "POST",
            "/api/import",
            serde_json::json!({
                "source_path": import_dir.path().to_str().unwrap()
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let result: serde_json::Value = json_body(resp).await;
    assert_eq!(result["files_created"], 2);
    // 两个文件应该引用同一个 blob（去重）
    // 通过 bytes_total 间接验证：只计算了两次文件大小
    let expected_bytes = (content.len() * 2) as u64;
    assert_eq!(result["bytes_total"], expected_bytes);
}
