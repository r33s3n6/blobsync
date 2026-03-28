mod common;

use common::{create_server_folder, setup, TestEnv};
use domain::{
    Blob, BlobId, CacheTier, Node, NodeId, NodeType, SortOrder, SyncStatus,
};

/// 在服务端创建带 blob 的文件节点（含 resampled 和原始文件）
async fn create_server_file_with_blob(
    env: &TestEnv,
    name: &str,
    parent_id: Option<NodeId>,
    content: &[u8],
) -> (Node, Blob) {
    let blob_store = server::blob_store::BlobStore::new(env._server_dir.path().join("blobs"));
    let (hash, _storage_key) = blob_store.store(content).await.unwrap();

    // 生成变体并按推导 key 存储（key 由 content_hash 确定，无需写 DB）
    let content_vec = content.to_vec();
    let hash_c = hash.clone();
    let (resampled_data, thumb_data) = tokio::task::spawn_blocking(move || {
        (
            server::blob_store::variants::generate_resampled(&content_vec).ok().flatten(),
            server::blob_store::variants::generate_thumbnail(&content_vec).ok().flatten(),
        )
    })
    .await
    .unwrap();

    let h = &hash;
    if let Some(ref d) = resampled_data {
        let key = format!("_resampled/{}/{}/{}.webp", &h[..2], &h[2..4], h);
        blob_store.store_with_key(&key, d).await.unwrap();
    }
    if let Some(ref d) = thumb_data {
        let key = format!("_thumb/{}/{}/{}.webp", &h[..2], &h[2..4], h);
        blob_store.store_with_key(&key, d).await.unwrap();
    }
    drop(hash_c);

    let mime = mime_guess::from_path(name)
        .first_or_octet_stream()
        .to_string();
    let ext = std::path::Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_string())
        .unwrap_or_default();

    let blob = Blob {
        id: BlobId::new(),
        content_hash: hash,
        size_bytes: content.len() as i64,
        mime,
        ext,
        created_at: chrono::Utc::now(),
    };
    server::db::blobs::insert(&env.server_pool, &blob)
        .await
        .unwrap();

    let now = chrono::Utc::now();
    let node = Node {
        id: NodeId::new(),
        parent_id,
        name: name.to_string(),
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
    server::db::nodes::insert(&env.server_pool, &node)
        .await
        .unwrap();

    (node, blob)
}

/// 生成简单的 PNG 图片数据（用于测试 resampled 生成）
/// seed 参数确保每次生成不同内容（避免 content_hash 冲突）
fn make_test_image(width: u32, height: u32, seed: u8) -> Vec<u8> {
    use image::{ImageFormat, RgbImage};
    let img = RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([
            ((x + seed as u32) % 256) as u8,
            ((y + seed as u32) % 256) as u8,
            seed.wrapping_mul(37),
        ])
    });
    let mut buf = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    buf
}

/// 辅助：bootstrap 客户端
async fn bootstrap(env: &TestEnv) {
    client::sync::bootstrap(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();
}

/// 辅助：incremental_pull
async fn pull(env: &TestEnv) {
    client::sync::incremental_pull(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
    )
    .await
    .unwrap();
}

// ---- effective_pin 继承测试 ----

/// 文件自身 pin_level=None → 继承父级
#[tokio::test]
async fn test_effective_pin_inherits_from_parent() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "Photos", None).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, _) =
        create_server_file_with_blob(&env, "a.png", Some(folder.id), &img).await;

    bootstrap(&env).await;

    // 设置文件夹 pin_level = Resampled
    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    // 重新加载内存树
    reload_tree(&env).await;

    let ep = env.client_tree.effective_pin_level(file_node.id);
    assert_eq!(ep, CacheTier::Resampled, "文件应继承父文件夹的 pin_level");
}

/// 深层覆盖：文件自身设置覆盖父级
#[tokio::test]
async fn test_effective_pin_self_overrides_parent() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "Photos", None).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, _) =
        create_server_file_with_blob(&env, "b.png", Some(folder.id), &img).await;

    bootstrap(&env).await;

    // 文件夹 pin = Resampled，文件 pin = Full
    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::Full)
        .await
        .unwrap();
    reload_tree(&env).await;

    let ep = env.client_tree.effective_pin_level(file_node.id);
    assert_eq!(ep, CacheTier::Full, "文件自身 pin_level 应覆盖父级");
}

/// 多级嵌套：祖父 → 父 → 子，中间层覆盖
#[tokio::test]
async fn test_effective_pin_deep_nesting() {
    let env = setup().await;

    let grandparent = create_server_folder(&env.server_pool, "GP", None).await;
    let parent = create_server_folder(&env.server_pool, "P", Some(grandparent.id)).await;
    let child_folder = create_server_folder(&env.server_pool, "C", Some(parent.id)).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, _) =
        create_server_file_with_blob(&env, "deep.png", Some(child_folder.id), &img).await;

    bootstrap(&env).await;

    // 祖父 = Full, 父 = None (继承), 子文件夹 = None (继承)
    client::db::nodes::set_pin_level(&env.client_pool, grandparent.id, CacheTier::Full)
        .await
        .unwrap();
    reload_tree(&env).await;

    assert_eq!(
        env.client_tree.effective_pin_level(file_node.id),
        CacheTier::Full,
        "深层嵌套应能继承祖父级 pin"
    );

    // 父 = Resampled，覆盖祖父
    client::db::nodes::set_pin_level(&env.client_pool, parent.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    assert_eq!(
        env.client_tree.effective_pin_level(file_node.id),
        CacheTier::Resampled,
        "中间层 pin 应覆盖祖父级"
    );
}

/// 根节点无 pin 设置 → effective = None
#[tokio::test]
async fn test_effective_pin_root_none() {
    let env = setup().await;
    let img = make_test_image(100, 100, 0);
    let (file_node, _) =
        create_server_file_with_blob(&env, "root_file.png", None, &img).await;

    bootstrap(&env).await;

    assert_eq!(
        env.client_tree.effective_pin_level(file_node.id),
        CacheTier::None,
        "无任何 pin 设置时 effective_pin 应为 None"
    );
}

// ---- list_pin_unsatisfied 测试 ----

/// pin_level > content_tier 的文件应出现在 unsatisfied 列表中
#[tokio::test]
async fn test_list_pin_unsatisfied_basic() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "Pinned", None).await;
    let img1 = make_test_image(2000, 1500, 1);
    let (file1, _) =
        create_server_file_with_blob(&env, "need_dl.png", Some(folder.id), &img1).await;
    let img2 = make_test_image(2000, 1500, 2);
    let (file2, _) =
        create_server_file_with_blob(&env, "no_need.png", Some(folder.id), &img2).await;

    bootstrap(&env).await;

    // 文件夹 pin = Resampled
    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    let unsatisfied = env.client_tree.list_pin_unsatisfied();
    assert_eq!(unsatisfied.len(), 2, "两个文件都应不满足 pin 要求");

    // 验证结果包含正确的 node_id
    let ids: Vec<NodeId> = unsatisfied.iter().map(|(id, _, _, _)| *id).collect();
    assert!(ids.contains(&file1.id));
    assert!(ids.contains(&file2.id));
}

/// content_tier 已满足的文件不应出现
#[tokio::test]
async fn test_list_pin_unsatisfied_already_satisfied() {
    let env = setup().await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, blob) =
        create_server_file_with_blob(&env, "satisfied.png", None, &img).await;

    bootstrap(&env).await;

    // 模拟 blob 已下载（content_tier = Full 由 has_original 推断）
    client::db::blobs::mark_has_original(&env.client_pool, blob.id)
        .await
        .unwrap();
    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    let unsatisfied = env.client_tree.list_pin_unsatisfied();
    assert!(
        unsatisfied.is_empty(),
        "content_tier >= pin_level 时不应出现在 unsatisfied 列表"
    );
}

// ---- 实际下载测试 ----

/// 设置 pin 后 trigger_pin_download 下载 resampled
#[tokio::test]
async fn test_pin_download_resampled() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "DL", None).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, blob) =
        create_server_file_with_blob(&env, "dl_me.png", Some(folder.id), &img).await;

    bootstrap(&env).await;

    // 设置 pin = Resampled
    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    // 触发下载
    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    // 验证 content_tier 已更新（由 tree 推断自 blobs.has_resampled）
    let cn = env.client_tree.get_by_id(file_node.id).unwrap();
    assert_eq!(
        cn.content_tier,
        CacheTier::Resampled,
        "下载后 content_tier 应为 Resampled"
    );

    // 验证 resampled 缓存存在
    assert!(
        env.client_cache.has_resampled(&blob.content_hash),
        "resampled 文件应存在于缓存中"
    );
}

/// 设置 pin=Full 后下载原始文件
#[tokio::test]
async fn test_pin_download_full() {
    let env = setup().await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, blob) =
        create_server_file_with_blob(&env, "full_dl.png", None, &img).await;

    bootstrap(&env).await;

    // pin = Full
    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::Full)
        .await
        .unwrap();
    reload_tree(&env).await;

    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    let cn = env.client_tree.get_by_id(file_node.id).unwrap();
    assert_eq!(cn.content_tier, CacheTier::Full);
    assert!(env.client_cache.has_blob(&blob.content_hash));
}

/// 文件夹 pin 影响所有子文件
#[tokio::test]
async fn test_folder_pin_downloads_children() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "Batch", None).await;
    let img1 = make_test_image(2000, 1500, 3);
    let (f1, _) =
        create_server_file_with_blob(&env, "c1.png", Some(folder.id), &img1).await;
    let img2 = make_test_image(2000, 1500, 4);
    let (f2, _) =
        create_server_file_with_blob(&env, "c2.png", Some(folder.id), &img2).await;

    bootstrap(&env).await;

    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    let cn1 = env.client_tree.get_by_id(f1.id).unwrap();
    let cn2 = env.client_tree.get_by_id(f2.id).unwrap();
    assert_eq!(cn1.content_tier, CacheTier::Resampled);
    assert_eq!(cn2.content_tier, CacheTier::Resampled);
}

// ---- 移动场景 ----

/// 文件移动到 pin 文件夹后，应出现在 unsatisfied 列表
#[tokio::test]
async fn test_move_file_into_pinned_folder() {
    let env = setup().await;
    let pinned = create_server_folder(&env.server_pool, "Pinned", None).await;
    let unpinned = create_server_folder(&env.server_pool, "Unpinned", None).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, _) =
        create_server_file_with_blob(&env, "movable.png", Some(unpinned.id), &img).await;

    bootstrap(&env).await;

    // 设置 pinned 文件夹 pin = Resampled
    client::db::nodes::set_pin_level(&env.client_pool, pinned.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    // 此时文件在 unpinned 下，不应 unsatisfied
    let unsatisfied = env.client_tree.list_pin_unsatisfied();
    assert!(unsatisfied.is_empty(), "unpinned 文件夹下的文件不应被要求下载");

    // 移动文件到 pinned 文件夹
    client::db::nodes::move_node(&env.client_pool, file_node.id, Some(pinned.id))
        .await
        .unwrap();
    reload_tree(&env).await;

    let unsatisfied = env.client_tree.list_pin_unsatisfied();
    assert_eq!(
        unsatisfied.len(),
        1,
        "移入 pinned 文件夹后应出现在 unsatisfied 列表"
    );
    assert_eq!(unsatisfied[0].0, file_node.id);
}

/// 文件移出 pin 文件夹后，不再需要下载
#[tokio::test]
async fn test_move_file_out_of_pinned_folder() {
    let env = setup().await;
    let pinned = create_server_folder(&env.server_pool, "Pinned", None).await;
    let unpinned = create_server_folder(&env.server_pool, "Unpinned", None).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, _) =
        create_server_file_with_blob(&env, "movable.png", Some(pinned.id), &img).await;

    bootstrap(&env).await;

    client::db::nodes::set_pin_level(&env.client_pool, pinned.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    assert_eq!(env.client_tree.list_pin_unsatisfied().len(), 1);

    // 移出 pinned
    client::db::nodes::move_node(&env.client_pool, file_node.id, Some(unpinned.id))
        .await
        .unwrap();
    reload_tree(&env).await;

    assert!(
        env.client_tree.list_pin_unsatisfied().is_empty(),
        "移出 pinned 文件夹后不应再要求下载"
    );
}

// ---- 删除场景 ----

/// 删除文件后不应出现在 unsatisfied
#[tokio::test]
async fn test_deleted_file_not_in_unsatisfied() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "DelTest", None).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, _) =
        create_server_file_with_blob(&env, "doomed.png", Some(folder.id), &img).await;

    bootstrap(&env).await;

    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;
    assert_eq!(env.client_tree.list_pin_unsatisfied().len(), 1);

    // 删除文件
    client::db::nodes::soft_delete(&env.client_pool, file_node.id)
        .await
        .unwrap();
    reload_tree(&env).await;

    assert!(
        env.client_tree.list_pin_unsatisfied().is_empty(),
        "删除后不应出现在 unsatisfied"
    );
}

// ---- 同步后 pin 恢复测试 ----

/// 同步新增节点后，pin 要求应自动生效
#[tokio::test]
async fn test_sync_new_file_inherits_pin() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "SyncPin", None).await;

    bootstrap(&env).await;

    // 先设置文件夹 pin
    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();

    // 服务端新增文件
    let img = make_test_image(2000, 1500, 0);
    let (new_file, _) =
        create_server_file_with_blob(&env, "new_after_pin.png", Some(folder.id), &img).await;

    // 增量同步
    pull(&env).await;

    let unsatisfied = env.client_tree.list_pin_unsatisfied();
    let ids: Vec<NodeId> = unsatisfied.iter().map(|(id, _, _, _)| *id).collect();
    assert!(
        ids.contains(&new_file.id),
        "同步新增的文件应继承文件夹 pin 并出现在 unsatisfied"
    );
}

/// 同步完成后触发 pin 下载，新文件被下载
#[tokio::test]
async fn test_full_sync_triggers_pin_download() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "AutoDL", None).await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, blob) =
        create_server_file_with_blob(&env, "auto.png", Some(folder.id), &img).await;

    bootstrap(&env).await;

    // 设置 pin
    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    // 手动触发 pin 下载（模拟 full_sync 后的行为）
    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    assert!(env.client_cache.has_resampled(&blob.content_hash));
    assert_eq!(pin_state.pending_count(), 0);
}

// ---- 进度跟踪测试 ----

/// PinDownloadState 正确追踪 pending 数量
#[tokio::test]
async fn test_pin_download_state_tracking() {
    let env = setup().await;
    let folder = create_server_folder(&env.server_pool, "Track", None).await;
    let img1 = make_test_image(2000, 1500, 5);
    let _ = create_server_file_with_blob(&env, "t1.png", Some(folder.id), &img1).await;
    let img2 = make_test_image(2000, 1500, 6);
    let _ = create_server_file_with_blob(&env, "t2.png", Some(folder.id), &img2).await;
    let img3 = make_test_image(2000, 1500, 7);
    let _ = create_server_file_with_blob(&env, "t3.png", Some(folder.id), &img3).await;

    bootstrap(&env).await;

    client::db::nodes::set_pin_level(&env.client_pool, folder.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    // 下载完成后 pending 应为 0
    assert_eq!(pin_state.pending_count(), 0);
}

// ---- 修改 pin 级别测试 ----

/// 提升 pin 级别后重新触发下载
#[tokio::test]
async fn test_upgrade_pin_level_triggers_download() {
    let env = setup().await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, blob) =
        create_server_file_with_blob(&env, "upgrade.png", None, &img).await;

    bootstrap(&env).await;

    // 先 pin 到 Resampled
    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::Resampled)
        .await
        .unwrap();
    reload_tree(&env).await;

    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    assert!(env.client_cache.has_resampled(&blob.content_hash));
    assert!(!env.client_cache.has_blob(&blob.content_hash));

    // 提升到 Full
    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::Full)
        .await
        .unwrap();
    reload_tree(&env).await;

    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    assert!(
        env.client_cache.has_blob(&blob.content_hash),
        "升级到 Full 后应下载原始文件"
    );
}

/// 降低 pin 级别不会触发额外操作（不删除已下载内容）
#[tokio::test]
async fn test_downgrade_pin_no_delete() {
    let env = setup().await;
    let img = make_test_image(2000, 1500, 0);
    let (file_node, blob) =
        create_server_file_with_blob(&env, "downgrade.png", None, &img).await;

    bootstrap(&env).await;

    // 先 Full
    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::Full)
        .await
        .unwrap();
    reload_tree(&env).await;

    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    assert!(env.client_cache.has_blob(&blob.content_hash));

    // 降到 None
    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::None)
        .await
        .unwrap();
    reload_tree(&env).await;

    // 已下载的文件不应被删除
    assert!(
        env.client_cache.has_blob(&blob.content_hash),
        "降级 pin 不应删除已缓存内容"
    );
    assert!(
        env.client_tree.list_pin_unsatisfied().is_empty(),
        "降级后无 unsatisfied"
    );
}

// ---- 非图片文件测试 ----

/// 非图片文件设置 pin=Full 后下载原始文件
#[tokio::test]
async fn test_pin_non_image_file() {
    let env = setup().await;
    let (file_node, blob) =
        create_server_file_with_blob(&env, "data.txt", None, b"some text content").await;

    bootstrap(&env).await;

    client::db::nodes::set_pin_level(&env.client_pool, file_node.id, CacheTier::Full)
        .await
        .unwrap();
    reload_tree(&env).await;

    let pin_state = client::pin_download::PinDownloadState::new();
    client::pin_download::trigger_pin_download(
        &env.client_pool,
        &env.client_cache,
        &env.client_tree,
        &env.server_url,
        &pin_state,
    )
    .await;

    assert!(env.client_cache.has_blob(&blob.content_hash));
}

// ---- 辅助函数 ----

/// 重新加载内存树
async fn reload_tree(env: &TestEnv) {
    let nodes = client::db::nodes::list_all(&env.client_pool)
        .await
        .unwrap_or_default();
    let blob_rows = client::db::blobs::list_all_with_cache(&env.client_pool)
        .await
        .unwrap_or_default();
    let blobs: Vec<(domain::BlobId, client::tree::BlobInfo)> = blob_rows
        .into_iter()
        .map(|(blob, cache)| {
            (
                blob.id,
                client::tree::BlobInfo {
                    mime: blob.mime,
                    has_original: cache.has_original,
                    has_resampled: cache.has_resampled,
                    has_thumbnail: cache.has_thumbnail,
                },
            )
        })
        .collect();
    env.client_tree.load(nodes, blobs);
}
