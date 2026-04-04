# Test Gap Tracking

## 目的

这份文档用来跟踪 blobsync 当前已识别的测试缺口，区分：

- 已在本轮补齐并进入回归
- 仍需继续补齐，但需要更多故障注入或测试基建支持

目标不是罗列测试文件，而是把关键语义一一锁死，避免“主流程能跑通”掩盖恢复逻辑、冲突逻辑和状态机边界问题。

## 本轮已补齐

### 1. ConflictLocal 服务层约束

风险：ConflictLocal 节点是纯本地对象，任何后续增删改移动都不应重新进入 pending_ops；这条语义如果没有测试，最容易在服务层重构时被悄悄破坏。

- 已补测试：crates/client/tests/nodes_service_test.rs
- 新增用例：
  - test_create_node_under_conflict_parent_stays_conflict_local_and_skips_pending
  - test_conflict_local_update_move_delete_do_not_enqueue_pending
- 锁定语义：
  - ConflictLocal 父节点下新建子节点必须继续是 ConflictLocal
  - ConflictLocal 节点 update/move/delete 不得生成 pending op

### 2. 导入边界与去重

风险：导入流程串联了缓存写入、blob upsert、node insert、pending 入队和内存树更新，边界条件一旦漏测，很容易留下“能导入，但状态脏了”的问题。

- 已补测试：crates/client/tests/import_edge_test.rs
- 新增用例：
  - test_import_invalid_source_path_returns_error_without_side_effects
  - test_import_skips_hidden_and_empty_files
  - test_import_reuses_existing_blob_for_duplicate_content
  - test_import_into_conflict_parent_stays_conflict_local_and_skips_upload_queue
- 锁定语义：
  - 非目录源路径必须快速失败且不落任何副作用
  - 隐藏文件和空文件不能污染节点、blob 和 pending 队列
  - 相同内容必须复用 blob，而不是重复排队上传
  - 导入到 ConflictLocal 父节点时只能产生纯本地节点

### 3. BlobCache 启动恢复与完整性校验

风险：BlobCache 的核心约束是“文件系统即真相”。如果 scan、hash 校验和内存状态重建没测试，重启恢复就是盲区。

- 已补测试：crates/client/tests/cache_recovery_test.rs
- 新增用例：
  - test_scan_restores_cache_state_for_fresh_instance
  - test_scan_clears_stale_in_memory_state_after_file_removed
  - test_store_blob_downloaded_rejects_hash_mismatch_without_writing_file
- 锁定语义：
  - 新实例 scan 后必须能从磁盘恢复 blob/resampled/thumbnail 状态
  - 删除底层文件后重新 scan 必须清除陈旧内存状态
  - 原始 blob 下载 hash 不匹配时不能留下半成品文件

### 4. Pending op 损坏数据与清扫路径

风险：pending_ops 是同步主数据流的一部分。一条坏记录如果没有测试，可能让整批 push 在上线后直接失效。

- 已补测试：crates/client/tests/pending_test.rs
- 新增用例：
  - test_to_push_operation_rejects_payload_kind_mismatch
  - test_to_push_operation_rejects_malformed_payload
  - test_prune_resolved_clears_synced_and_missing_nodes
  - test_push_changes_returns_error_for_malformed_pending_payload
- 锁定语义：
  - op_type 与 payload kind 不一致必须立即失败
  - 坏 JSON 不能悄悄吞掉
  - 已 Synced 或节点已不存在的 pending op 必须被 prune_resolved 清理

### 5. 事件广播基础语义

风险：当前 WebUI 依赖事件推送刷新状态。如果事件顺序、丢失和关键事件发送没有测试，UI 正确性只是碰巧成立。

- 已补测试：crates/client/tests/ws_event_test.rs
- 新增用例：
  - test_broadcaster_lagged_receiver_reports_error
  - test_bootstrap_emits_sync_completed_event
  - test_nodes_service_emits_nodes_changed_with_node_id
- 锁定语义：
  - receiver 落后时必须暴露 lagged，而不是无声吞掉
  - bootstrap 完成必须广播 SyncCompleted
  - create/update/delete 都必须广播 NodesChanged 且 node_id 正确

### 6. Pin 下载失败分支

风险：现有 pin 测试几乎全是成功路径，没有锁住“网络失败后 pending 和 active 应该怎么收口”。

- 已补测试：crates/client/tests/pin_failure_test.rs
- 新增用例：
  - test_trigger_pin_download_keeps_pending_after_network_failure
- 锁定语义：
  - 下载失败后 pending 数必须保留，active 必须复位
  - 失败前后都要广播 PinProgress，且不能错误标记本地缓存完成

### 7. 服务端 blob / variant 接口

风险：此前客户端只能间接覆盖服务端 blob 接口的成功路径，服务端自己的 thumbnail/resampled 生成、降级和失败状态几乎没有独立回归。

- 已补测试：crates/server/tests/blobs_api_test.rs
- 新增用例：
  - test_resampled_for_non_image_falls_back_to_original_blob
  - test_thumbnail_for_non_image_returns_not_found
  - test_thumbnail_request_generates_variant_and_marks_status_done
  - test_corrupt_image_thumbnail_returns_not_found_and_keeps_pending_status
- 锁定语义：
  - 非图片请求 resampled 时必须降级返回原始内容
  - 非图片请求 thumbnail 必须返回 404
  - 按需生成 thumbnail 后，响应、磁盘文件和 DB 状态必须一致
  - 损坏图片不能伪造成功，也不能错误推进变体状态

### 8. 服务端 sync push 细粒度结构冲突

风险：此前客户端间接覆盖了一部分冲突路径，但 ParentNotFolder、WouldCycle、以及 base_seq 触发的子树冲突缺少直接、窄而明确的服务端回归。

- 已补测试：crates/server/tests/sync_push_api_test.rs
- 新增用例：
  - test_push_move_rejects_parent_not_folder
  - test_push_move_rejects_cycle_target
  - test_push_delete_conflicts_when_descendant_changed_after_base_seq
  - test_push_move_conflicts_when_descendant_changed_after_base_seq
  - test_subtree_changed_since_ignores_unrelated_subtree_updates
- 锁定语义：
  - move 到文件节点必须返回 ParentNotFolder
  - move 到后代节点必须返回 WouldCycle
  - base_seq 之后只要子树内部发生变化，delete/move 都必须冲突
  - subtree_changed_since 不能被无关子树的更新污染

### 9. WebSocket 路由端到端行为

风险：此前只验证了 broadcaster 和事件发送，没有真正锁住 /api/ws 的握手后转发、顺序和 ping/pong 行为。

- 已补测试：crates/client/tests/ws_route_test.rs
- 新增用例：
  - test_ws_route_forwards_broadcast_events_in_order
  - test_ws_route_replies_to_ping_with_pong
- 锁定语义：
  - 已连接 WebSocket 必须按顺序收到广播事件
  - ping/pong 控制帧必须在真实路由上正确工作

### 10. 本地新增删除折叠与 delete conflict 收敛

风险：纯本地导入后立刻删除，如果仍保留 create/delete 组合 op，会把“从未存在于远端”的对象误推到服务端冲突路径；同时 delete conflict 若继续复制到 conflict 树，会把远端本就保留在原地的子树重复一份，制造噪音。

- 已补测试：crates/client/tests/sync_push_test.rs, crates/client/tests/sync_conflict_test.rs
- 新增用例：
  - test_delete_unsynced_import_discards_local_subtree_without_conflict
  - test_delete_ancestor_after_local_child_update_leaves_no_orphan_pending
  - test_delete_ancestor_conflict_prefers_remote_subtree_without_conflict_copy
  - test_cross_client_delete_conflict_prefers_remote_subtree_without_conflict_copy
- 锁定语义：
  - 纯本地导入内容在首次同步前删除，必须直接清掉 pending 和孤儿 blob 元数据，不能再进入 conflict 路径
  - 祖先 delete 必须吞掉本地更早的子树 pending op，避免同一客户端自己的旧修改把后续 delete 打成 conflict
  - 本地 delete 遇到远端子树修改时，客户端直接接受远端权威结果，不再额外落 conflict 副本

### 11. Bootstrap 快照收敛

风险：`force_bootstrap` 往往由无关结构冲突触发；如果 bootstrap 只 upsert 不清理缺失节点，客户端会永久保留服务端已删除的旧 `Synced` 节点，最终让随机一致性测试和多客户端视图分叉。

- 已补测试：crates/client/tests/sync_basic_test.rs, crates/client/tests/sync_random_test.rs
- 新增用例：
  - test_bootstrap_prunes_missing_synced_nodes
- 锁定语义：
  - bootstrap 必须把本地 `SyncStatus::Synced` 视图收敛到服务端全量快照
  - unrelated conflict 导致的 `force_bootstrap` 不能把服务端已删除节点重新留在客户端

## 仍待补齐

### 1. 导入半失败回滚

现状：虽然已覆盖输入边界和 ConflictLocal 分支，但还没有故障注入来锁住“导入到一半失败后 DB、缓存、pending 是否一致”。

建议补法：

- 给 import 流程引入可替换的文件读取或 blob 存储抽象
- 在测试里注入“第 N 个文件读取失败”“blob 写入失败”“DB insert 失败”
- 明确目标语义后补回归：全回滚，或可恢复的部分成功语义

### 2. 服务端变体生成剩余失败矩阵

现状：已补服务端 blob/variant 的基础接口回归，但仍缺少更难的失败矩阵：磁盘写失败、视频 thumbnail 失败、后台生成与按需生成并发/幂等。

建议补法：

- 覆盖视频截图失败、磁盘写失败、按需生成与后台生成幂等
- 若要测磁盘写失败，需给 BlobStore 或 variants 层引入可替换失败注入点

### 3. WebSocket 剩余路由语义

现状：已覆盖真实握手后的事件转发与 ping/pong，但 lagged 跨 socket 场景、断连后的清理、以及高频事件下的顺序/丢失恢复还没做端到端回归。

建议补法：

- 覆盖 lagged、客户端断开和高频事件下的顺序保证

### 4. 结构冲突剩余矩阵

现状：已补 ParentNotFolder、WouldCycle 和 descendant-only base_seq 冲突；剩余还缺 ParentNotFound、NodeNotFound、重复 delete/move 幂等、以及 update base_version 冲突的 server 直测。

建议补法：

- 直接面向 server push API 和 server db::nodes 写测试
- 把剩余拒绝码和幂等分支补成一组窄测试，不要只通过 client full_sync 间接覆盖

## 回归要求

每次补测试后，至少运行：

- cargo test -p client
- cargo test -p server