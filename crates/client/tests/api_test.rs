/// 客户端 HTTP API 集成测试
/// 使用 tower::ServiceExt::oneshot 在进程内发起真实 HTTP 请求，
/// 验证路由、业务逻辑、错误响应、状态码等各种正常/异常场景。
mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use client::ws::Broadcaster;
use client::{AppState, api};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

// ---- 测试环境 ----

struct ApiTestEnv {
    app: axum::Router,
    // 持有临时目录，析构时自动清理
    _dir: TempDir,
}

async fn setup_api() -> ApiTestEnv {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("test.db");
    let pool = client::db::create_pool(db_path.to_str().unwrap())
        .await
        .unwrap();
    client::db::migrate(&pool).await.unwrap();

    let cache = client::cache::BlobCache::new(dir.path().join("cache"));
    cache.ensure_dirs().await.unwrap();

    let tree = client::tree::NodeTree::new();
    let broadcaster = Broadcaster::new();
    let pin_state = client::pin_download::PinDownloadState::new();

    let state = AppState {
        db: pool,
        cache,
        tree,
        server_url: None, // 无服务端；测试本地 API 行为
        pin_state,
        broadcaster,
    };

    ApiTestEnv {
        app: api::router(state),
        _dir: dir,
    }
}

// ---- 请求构造辅助函数 ----

fn get_req(path: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(path)
        .body(Body::empty())
        .unwrap()
}

fn post_req(path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn patch_req(path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(Method::PATCH)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn delete_req(path: &str) -> Request<Body> {
    Request::builder()
        .method(Method::DELETE)
        .uri(path)
        .body(Body::empty())
        .unwrap()
}

/// 发送请求并返回 (状态码, 响应体 JSON)
async fn call(app: axum::Router, req: Request<Body>) -> (StatusCode, Value) {
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

// ---- 正常路径：节点 CRUD ----

#[tokio::test]
async fn test_list_roots_empty() {
    let env = setup_api().await;
    let (status, body) = call(env.app, get_req("/api/nodes/roots")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn test_create_root_folder() {
    let env = setup_api().await;
    let (status, node) = call(
        env.app,
        post_req(
            "/api/nodes",
            json!({ "name": "Photos", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(node["name"], "Photos");
    assert_eq!(node["node_type"], "Folder");
    assert!(node["id"].is_string());
    assert!(node["parent_id"].is_null());
    // 本地新建，sync_status 必须为 LocalOnly
    assert_eq!(node["sync_status"], "LocalOnly");
}

#[tokio::test]
async fn test_create_and_list_children_sorted() {
    let env = setup_api().await;

    // 创建父文件夹
    let (_, folder) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Parent", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let folder_id = folder["id"].as_str().unwrap();

    // 按非字典序顺序创建三个子文件夹
    for name in &["Zebra", "Apple", "Mango"] {
        call(
            env.app.clone(),
            post_req(
                "/api/nodes",
                json!({ "name": name, "node_type": "Folder", "parent_id": folder_id }),
            ),
        )
        .await;
    }

    let (status, children) = call(
        env.app.clone(),
        get_req(&format!("/api/nodes/{}/children", folder_id)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = children
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    // 默认 NameAsc 排序
    assert_eq!(names, vec!["Apple", "Mango", "Zebra"]);
}

#[tokio::test]
async fn test_get_node() {
    let env = setup_api().await;
    let (_, created) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "GetMe", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let id = created["id"].as_str().unwrap();

    let (status, fetched) = call(env.app, get_req(&format!("/api/nodes/{}", id))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fetched["id"], id);
    assert_eq!(fetched["name"], "GetMe");
}

#[tokio::test]
async fn test_update_metadata() {
    let env = setup_api().await;
    let (_, node) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "OldName", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let id = node["id"].as_str().unwrap();

    let (status, updated) = call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}", id),
            json!({ "name": "NewName", "rating": 4, "tags": ["a", "b"] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["name"], "NewName");
    assert_eq!(updated["rating"], 4);
    assert_eq!(updated["tags"], json!(["a", "b"]));
}

#[tokio::test]
async fn test_update_remark_and_clear() {
    let env = setup_api().await;
    let (_, node) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "N", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let id = node["id"].as_str().unwrap();

    // 设置备注
    let (s1, u1) = call(
        env.app.clone(),
        patch_req(&format!("/api/nodes/{}", id), json!({ "remark": "hello" })),
    )
    .await;
    assert_eq!(s1, StatusCode::OK);
    assert_eq!(u1["remark"], "hello");

    // 清空备注（null）
    let (s2, u2) = call(
        env.app.clone(),
        patch_req(&format!("/api/nodes/{}", id), json!({ "remark": null })),
    )
    .await;
    assert_eq!(s2, StatusCode::OK);
    assert!(u2["remark"].is_null());
}

#[tokio::test]
async fn test_delete_node_disappears_from_roots() {
    let env = setup_api().await;
    let (_, node) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "ToDelete", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let id = node["id"].as_str().unwrap();

    let (status, resp) = call(env.app.clone(), delete_req(&format!("/api/nodes/{}", id))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(resp["deleted"].as_i64().unwrap() >= 1);

    let (_, roots) = call(env.app, get_req("/api/nodes/roots")).await;
    assert!(!roots.as_array().unwrap().iter().any(|n| n["id"] == id));
}

// ---- 移动节点 ----

#[tokio::test]
async fn test_move_node_between_folders() {
    let env = setup_api().await;

    let (_, fa) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "A", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let (_, fb) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "B", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let (_, child) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Child", "node_type": "Folder", "parent_id": fa["id"] }),
        ),
    )
    .await;
    let a_id = fa["id"].as_str().unwrap();
    let b_id = fb["id"].as_str().unwrap();
    let child_id = child["id"].as_str().unwrap();

    let (status, _) = call(
        env.app.clone(),
        post_req(
            &format!("/api/nodes/{}/move", child_id),
            json!({ "new_parent_id": b_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // A 的子节点应为空
    let (_, a_children) = call(
        env.app.clone(),
        get_req(&format!("/api/nodes/{}/children", a_id)),
    )
    .await;
    assert_eq!(a_children.as_array().unwrap().len(), 0);

    // B 的子节点应包含 child
    let (_, b_children) = call(
        env.app.clone(),
        get_req(&format!("/api/nodes/{}/children", b_id)),
    )
    .await;
    assert_eq!(b_children.as_array().unwrap().len(), 1);
    assert_eq!(b_children[0]["id"], child_id);
}

#[tokio::test]
async fn test_move_node_to_root() {
    let env = setup_api().await;
    let (_, folder) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Parent", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let (_, child) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Child", "node_type": "Folder", "parent_id": folder["id"] }),
        ),
    )
    .await;
    let child_id = child["id"].as_str().unwrap();

    let (status, _) = call(
        env.app.clone(),
        post_req(
            &format!("/api/nodes/{}/move", child_id),
            json!({ "new_parent_id": null }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 根节点列表应包含 child
    let (_, roots) = call(env.app, get_req("/api/nodes/roots")).await;
    assert!(
        roots
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == child_id)
    );
}

// ---- pin 级别 ----

#[tokio::test]
async fn test_set_pin_level_folder_and_child_inherits() {
    let env = setup_api().await;

    let (_, folder) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Photos", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let folder_id = folder["id"].as_str().unwrap();

    let (_, child) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "photo.png", "node_type": "File", "parent_id": folder_id }),
        ),
    )
    .await;
    let child_id = child["id"].as_str().unwrap();

    // 设置文件夹 pin = Resampled
    let (status, _) = call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}/pin-level", folder_id),
            json!({ "pin_level": "Resampled" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 验证文件夹 pin_level 已更新
    let (_, updated_folder) = call(
        env.app.clone(),
        get_req(&format!("/api/nodes/{}", folder_id)),
    )
    .await;
    assert_eq!(updated_folder["pin_level"], "Resampled");

    // 子节点 effective_pin 应继承文件夹
    let (_, updated_child) = call(
        env.app.clone(),
        get_req(&format!("/api/nodes/{}", child_id)),
    )
    .await;
    assert_eq!(updated_child["effective_pin"], "Resampled");
    // 无本地文件，pin 未满足
    assert_eq!(updated_child["pin_satisfied"], false);
}

#[tokio::test]
async fn test_set_pin_level_file_overrides_parent() {
    let env = setup_api().await;

    let (_, folder) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Dir", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let folder_id = folder["id"].as_str().unwrap();
    let (_, file) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "f.png", "node_type": "File", "parent_id": folder_id }),
        ),
    )
    .await;
    let file_id = file["id"].as_str().unwrap();

    // 文件夹设为 Resampled，文件自身设为 Full
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}/pin-level", folder_id),
            json!({ "pin_level": "Resampled" }),
        ),
    )
    .await;
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}/pin-level", file_id),
            json!({ "pin_level": "Full" }),
        ),
    )
    .await;

    let (_, updated) = call(env.app.clone(), get_req(&format!("/api/nodes/{}", file_id))).await;
    // 文件自身的 Full 覆盖父级 Resampled
    assert_eq!(updated["effective_pin"], "Full");
}

#[tokio::test]
async fn test_pin_level_none_inherits_no_pin() {
    let env = setup_api().await;

    let (_, folder) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "NoPin", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let folder_id = folder["id"].as_str().unwrap();
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}/pin-level", folder_id),
            json!({ "pin_level": "None" }),
        ),
    )
    .await;
    let (_, file) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "f.png", "node_type": "File", "parent_id": folder_id }),
        ),
    )
    .await;
    let file_id = file["id"].as_str().unwrap();

    // 都不设 pin，effective_pin 应为 None
    let (_, node) = call(env.app.clone(), get_req(&format!("/api/nodes/{}", file_id))).await;
    assert_eq!(node["effective_pin"], "None");
    // 无 pin 要求 → 满足
    assert_eq!(node["pin_satisfied"], true);
}

// ---- 排序与封面 ----

#[tokio::test]
async fn test_children_sort_namedesc() {
    let env = setup_api().await;

    let (_, folder) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "F", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let folder_id = folder["id"].as_str().unwrap();

    // 切换文件夹排序为 NameDesc
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}", folder_id),
            json!({ "sort_order": "NameDesc" }),
        ),
    )
    .await;

    for name in &["Alpha", "Gamma", "Beta"] {
        call(
            env.app.clone(),
            post_req(
                "/api/nodes",
                json!({ "name": name, "node_type": "Folder", "parent_id": folder_id }),
            ),
        )
        .await;
    }

    let (_, children) = call(
        env.app.clone(),
        get_req(&format!("/api/nodes/{}/children", folder_id)),
    )
    .await;
    let names: Vec<&str> = children
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    // NameDesc 应为 Z→A
    assert_eq!(names, vec!["Gamma", "Beta", "Alpha"]);
}

// ---- 搜索 ----

#[tokio::test]
async fn test_search_by_name() {
    let env = setup_api().await;
    for name in &["apple", "banana", "apricot"] {
        call(
            env.app.clone(),
            post_req(
                "/api/nodes",
                json!({ "name": name, "node_type": "Folder", "parent_id": null }),
            ),
        )
        .await;
    }

    let (status, results) = call(env.app, get_req("/api/search?q=ap")).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = results
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"apple"));
    assert!(names.contains(&"apricot"));
    assert!(!names.contains(&"banana"));
}

#[tokio::test]
async fn test_search_by_rating() {
    let env = setup_api().await;

    let (_, n1) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "low", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let (_, n2) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "high", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;

    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}", n1["id"].as_str().unwrap()),
            json!({ "rating": 2 }),
        ),
    )
    .await;
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}", n2["id"].as_str().unwrap()),
            json!({ "rating": 5 }),
        ),
    )
    .await;

    let (status, results) = call(env.app, get_req("/api/search?min_rating=4")).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = results
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"high"));
    assert!(!names.contains(&"low"));
}

#[tokio::test]
async fn test_search_by_has_rating() {
    let env = setup_api().await;

    let (_, n1) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "rated", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "unrated", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}", n1["id"].as_str().unwrap()),
            json!({ "rating": 3 }),
        ),
    )
    .await;

    let (status, results) = call(env.app, get_req("/api/search?has_rating=true")).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = results
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"rated"));
    assert!(!names.contains(&"unrated"));
}

#[tokio::test]
async fn test_search_by_tag() {
    let env = setup_api().await;

    let (_, n1) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "tagged", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "no_tag", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}", n1["id"].as_str().unwrap()),
            json!({ "tags": ["nature"] }),
        ),
    )
    .await;

    let (status, results) = call(env.app, get_req("/api/search?tags=nature")).await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = results
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"tagged"));
    assert!(!names.contains(&"no_tag"));
}

#[tokio::test]
async fn test_list_tags() {
    let env = setup_api().await;
    let (_, node) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "n", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    call(
        env.app.clone(),
        patch_req(
            &format!("/api/nodes/{}", node["id"].as_str().unwrap()),
            json!({ "tags": ["nature", "outdoor"] }),
        ),
    )
    .await;

    let (status, tags) = call(env.app, get_req("/api/tags")).await;
    assert_eq!(status, StatusCode::OK);
    let tag_list: Vec<&str> = tags
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert!(tag_list.contains(&"nature"));
    assert!(tag_list.contains(&"outdoor"));
}

// ---- 同步状态 ----

#[tokio::test]
async fn test_sync_status_no_server() {
    let env = setup_api().await;
    let (status, summary) = call(env.app, get_req("/api/sync/status")).await;
    assert_eq!(status, StatusCode::OK);
    // 没有配置 SERVER_URL，server_connected=false
    assert_eq!(summary["server_connected"], false);
    assert_eq!(summary["pending_ops"], 0);
}

#[tokio::test]
async fn test_sync_status_pending_ops_after_create() {
    let env = setup_api().await;

    // 创建节点后，pending_ops 应 > 0
    call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "LocalFolder", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;

    let (status, summary) = call(env.app, get_req("/api/sync/status")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        summary["pending_ops"].as_i64().unwrap() > 0,
        "创建节点应产生待推送操作"
    );
}

#[tokio::test]
async fn test_sync_trigger_no_server_returns_bad_request() {
    let env = setup_api().await;
    // 未配置 SERVER_URL，trigger 应返回 400
    let (status, _) = call(env.app, post_req("/api/sync/trigger", json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ---- 错误路径 ----

#[tokio::test]
async fn test_get_nonexistent_node_returns_404() {
    let env = setup_api().await;
    let fake_id = domain::NodeId::new().to_string();
    let (status, _) = call(env.app, get_req(&format!("/api/nodes/{}", fake_id))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_list_children_nonexistent_returns_404() {
    let env = setup_api().await;
    let fake_id = domain::NodeId::new().to_string();
    let (status, _) = call(
        env.app,
        get_req(&format!("/api/nodes/{}/children", fake_id)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_create_node_under_nonexistent_parent_returns_404() {
    let env = setup_api().await;
    let fake_id = domain::NodeId::new().to_string();
    let (status, _) = call(
        env.app,
        post_req(
            "/api/nodes",
            json!({ "name": "child", "node_type": "Folder", "parent_id": fake_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_create_node_under_file_returns_400() {
    let env = setup_api().await;

    // 创建一个文件节点
    let (_, file_node) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "file.png", "node_type": "File", "parent_id": null }),
        ),
    )
    .await;
    let file_id = file_node["id"].as_str().unwrap();

    // 尝试在文件下创建子节点，应 400
    let (status, body) = call(
        env.app,
        post_req(
            "/api/nodes",
            json!({ "name": "child", "node_type": "Folder", "parent_id": file_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("文件"));
}

#[tokio::test]
async fn test_move_node_to_itself_returns_400() {
    let env = setup_api().await;
    let (_, node) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Self", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let id = node["id"].as_str().unwrap();

    let (status, _) = call(
        env.app,
        post_req(
            &format!("/api/nodes/{}/move", id),
            json!({ "new_parent_id": id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_move_node_into_descendant_returns_400() {
    let env = setup_api().await;
    let (_, parent) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Parent", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let parent_id = parent["id"].as_str().unwrap();

    let (_, child) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Child", "node_type": "Folder", "parent_id": parent_id }),
        ),
    )
    .await;
    let child_id = child["id"].as_str().unwrap();

    let (status, body) = call(
        env.app,
        post_req(
            &format!("/api/nodes/{}/move", parent_id),
            json!({ "new_parent_id": child_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("后代"));
}

#[tokio::test]
async fn test_update_nonexistent_node_returns_404() {
    let env = setup_api().await;
    let fake_id = domain::NodeId::new().to_string();
    let (status, _) = call(
        env.app,
        patch_req(&format!("/api/nodes/{}", fake_id), json!({ "name": "new" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_delete_nonexistent_node_returns_ok_with_zero() {
    // 删除不存在的节点：soft_delete 返回 0 affected，视为成功（幂等）
    let env = setup_api().await;
    let fake_id = domain::NodeId::new().to_string();
    let (status, resp) = call(env.app, delete_req(&format!("/api/nodes/{}", fake_id))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["deleted"], 0);
}

// ---- 幂等性 ----

#[tokio::test]
async fn test_set_pin_level_idempotent() {
    let env = setup_api().await;
    let (_, folder) = call(
        env.app.clone(),
        post_req(
            "/api/nodes",
            json!({ "name": "Folder", "node_type": "Folder", "parent_id": null }),
        ),
    )
    .await;
    let id = folder["id"].as_str().unwrap();

    // 连续设置两次相同的 pin level
    for _ in 0..2 {
        let (status, _) = call(
            env.app.clone(),
            patch_req(
                &format!("/api/nodes/{}/pin-level", id),
                json!({ "pin_level": "Resampled" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    let (_, updated) = call(env.app, get_req(&format!("/api/nodes/{}", id))).await;
    assert_eq!(updated["pin_level"], "Resampled");
}
