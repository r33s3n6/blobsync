mod common;

use std::collections::HashSet;

use common::random_harness::{TestHarness, diff_snapshots};
use common::{create_client, setup};
use domain::NodeId;
use rand::prelude::*;

/// 执行多轮随机操作 -> 全量同步 -> 验证三方一致
async fn run_random_session(seed: u64, rounds: usize, ops_per_round: usize) {
    let mut harness = TestHarness::new(seed).await;

    for round in 0..rounds {
        harness.round = round;
        let ops = harness.generate_ops(ops_per_round);
        for op in &ops {
            harness.execute_op(op).await;
        }
        harness.sync_all().await;
    }

    // 多轮同步确保变更完全传播
    for _ in 0..3 {
        harness.sync_all().await;
    }

    let server_snap = harness.snapshot_server().await;
    let c0_snap = harness.snapshot_client(0).await;
    let c1_snap = harness.snapshot_client(1).await;

    // 验证 pending_ops 清零
    for (i, c) in harness.clients.iter().enumerate() {
        let pending = client::db::ops::pending_count(&c.env.pool).await.unwrap();
        assert_eq!(pending, 0, "客户端 {i} 同步后仍有 {pending} 个 pending_ops");
    }

    // 验证三方一致
    let mut all_diffs = Vec::new();
    all_diffs.extend(diff_snapshots("client0", &c0_snap, "server", &server_snap));
    all_diffs.extend(diff_snapshots("client1", &c1_snap, "server", &server_snap));
    all_diffs.extend(diff_snapshots("client0", &c0_snap, "client1", &c1_snap));

    assert!(
        all_diffs.is_empty(),
        "seed={seed} 同步后三方不一致！\n服务端: {}\n客户端0: {}\n客户端1: {}\n差异:\n{}\n操作轨迹:\n{}",
        server_snap.len(),
        c0_snap.len(),
        c1_snap.len(),
        all_diffs.join("\n"),
        harness.history.join("\n")
    );

    // 验证每个客户端所有文件节点的 blob 元数据完整性
    harness.verify_blobs_complete().await;
}

#[tokio::test]
async fn test_random_sync_seed_42() {
    run_random_session(42, 3, 8).await;
}

#[tokio::test]
async fn test_random_sync_seed_123() {
    run_random_session(123, 3, 8).await;
}

#[tokio::test]
async fn test_random_sync_seed_999() {
    run_random_session(999, 3, 8).await;
}

#[tokio::test]
async fn test_random_sync_stress() {
    run_random_session(7777, 5, 15).await;
}

/// 仅服务端操作 -> 两客户端同步后一致
#[tokio::test]
async fn test_random_sync_server_only() {
    let env = setup().await;
    let c0 = create_client().await;
    let c1 = create_client().await;

    client::sync::bootstrap(
        &c0.pool,
        &c0.cache,
        &c0.tree,
        &env.server_url,
        &c0.broadcaster,
    )
    .await
    .unwrap();
    client::sync::bootstrap(
        &c1.pool,
        &c1.cache,
        &c1.tree,
        &env.server_url,
        &c1.broadcaster,
    )
    .await
    .unwrap();

    let mut rng = StdRng::seed_from_u64(555);
    for _ in 0..10 {
        let name = format!("sn_{}", rng.gen_range(0..u16::MAX));
        common::create_server_folder(&env.server_pool, &name, None).await;
    }

    let all = server::db::nodes::list_all_active(&env.server_pool)
        .await
        .unwrap();
    for n in all.iter().take(3) {
        server::db::nodes::soft_delete(&env.server_pool, n.id)
            .await
            .unwrap();
    }

    client::sync::full_sync(
        &c0.pool,
        &c0.cache,
        &c0.tree,
        &env.server_url,
        &c0.broadcaster,
    )
    .await
    .unwrap();
    client::sync::full_sync(
        &c1.pool,
        &c1.cache,
        &c1.tree,
        &env.server_url,
        &c1.broadcaster,
    )
    .await
    .unwrap();

    let server_all = server::db::nodes::list_all_active(&env.server_pool)
        .await
        .unwrap();
    let c0_all = client::db::nodes::list_all(&c0.pool).await.unwrap();
    let c1_all = client::db::nodes::list_all(&c1.pool).await.unwrap();

    assert_eq!(c0_all.len(), server_all.len());
    assert_eq!(c1_all.len(), server_all.len());

    let server_ids: HashSet<NodeId> = server_all.iter().map(|n| n.id).collect();
    let c0_ids: HashSet<NodeId> = c0_all.iter().map(|n| n.node.id).collect();
    let c1_ids: HashSet<NodeId> = c1_all.iter().map(|n| n.node.id).collect();
    assert_eq!(c0_ids, server_ids);
    assert_eq!(c1_ids, server_ids);
}
