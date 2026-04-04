# Architecture

## 总体架构

这是我们开发过程中的架构，server - client - webui
但我们最终希望client可以被部署为ios app, 所以请在设计中加以考虑

```
┌─────────────────────────────────┐
│  Client WebUI (React+Tailwind)  │  ← WebSocket 实时推送
│       localhost:5174            │
└────────────┬────────────────────┘
             │  HTTP + WebSocket
┌────────────▼────────────────────┐
│  Client (Rust)                  │
│  - SQLite 投影 DB（仅 facts）   │
│  - Blob 缓存（文件系统即真相）  │
│  - 同步引擎 + Pin 下载          │
│       localhost:3001            │
└────────────┬────────────────────┘
             │  HTTP
┌────────────▼────────────────────┐
│  Server (Rust)                  │
│  - SQLite 权威 DB + change_log  │
│  - Blob 存储 + 变体生成         │
│       0.0.0.0:3000              │
└─────────────────────────────────┘
```

## 核心原则

### Fact vs 缓存
- DB 只存 fact（不可从其他数据推导的信息）
- 可推导的状态在运行时计算：
  - 本地 content_tier → 扫描文件系统得知
  - effective_pin → 遍历祖先链
  - folder cover → 按排序方式取第一张图
  - 本地缩略图/resampled 可用性 → 文件系统
- 但是，考虑到文件较多时，启动时扫描慢，我们可以适当挂一些内容到数据库或另外的持久存储中
  - 例如 content_tier 需要扫描所有文件
  - 不过我们也可以使用lazy cache的方式，避免数据库存储，你可以自由设计

### Blob 是内容的最小单位
- 所有缓存属性挂在 blob 上，不挂在 node 上
- 多个 node 可指向同一个 blob，状态天然一致
- 变体路径从 content_hash 确定性推导，无需额外存储

### 网络不可靠
- 下载后校验 content_hash
- 上传时服务端校验 content_hash
- 失败重试 + 指数退避
- 部分同步不丢失进度（sync_seq 逐批保存）
- 不能期待网速很快，连接很快，尽量复用连接，减小传输来回


## 模块结构

```
crates/
├── domain/     # 纯类型，零 IO
├── server/     # 云端: HTTP API + SQLite + blob 存储 + 变体生成
└── client/     # 本地: 投影 DB + 文件缓存 + 同步引擎 + 本地 API + WebSocket
client-webui/   # React SPA，WebSocket 实时更新
```

### domain

纯领域类型，不依赖任何运行时或 IO。

- `NodeId`, `BlobId`: UUID v7（时间有序 + 全局唯一）
- `Node`: id, parent_id, name, node_type, blob_id, sort_order, remark, tags, rating, version, deleted, created_at, updated_at
- `BlobFact`: id, content_hash, size_bytes, mime, ext, created_at
  - 与同步协议共享，只包含不可变事实
  - `storage_key()`, `thumbnail_key()`, `resampled_key()` 从 content_hash 确定性推导
- `ServerBlob`: `BlobFact` + `thumbnail_status` + `resampled_status`
  - 仅服务端使用，表示本地派生变体状态
  - `thumbnail_status`/`resampled_status`: 三值状态 `VariantStatus`
    - `None(0)`: 不可能生成（MIME 类型不支持）
    - `Pending(1)`: 等待生成（已排队或后台任务尚未完成）
    - `Done(2)`: 已生成
  - 初始值由 MIME 类型决定：image/* → Pending/Pending，video/* → Pending/None，其他 → None/None
- `SyncStatus`: Synced / LocalOnly / Modified / PendingDelete / ConflictLocal
  - `ConflictLocal` 表示纯本地 conflict 节点，绝不进入同步协议
- `CacheTier`: None / Resampled / Full
  - 用于 `pin_level`（期望保留级别）和运行时 `content_tier`（实际缓存级别）
  - pin_level=None 表示"继承父级"，根节点默认无 pin
  - 本地新建的文件和文件夹默认 `pin_level=Full`，体现 local-first；服务端同步下来的节点仍默认 `None`
- `SortOrder`: 排序方式枚举
- `sort_nodes()`: 纯排序函数（文件夹始终在前）

### server

- **DB**: nodes, blobs, change_log
- **Blob 存储**: content-hash 二级目录寻址
- **变体生成**: 后台任务。图片 → thumbnail(300px WebP) + resampled(1280px WebP)；视频 → 仅 thumbnail(ffmpeg)；其他 → 无变体。完成后标记 blobs.thumbnail_status/resampled_status = Done
- **按需生成**: 客户端请求缩略图/resampled 时，服务端如尚未生成则当场生成（与后台任务幂等，无 race 问题）
- **API**: 节点 CRUD, 目录导入, blob 上传/下载/变体, bootstrap 全量快照, 增量变更, push
- **Bootstrap 响应**: 包含 nodes + blobs 的不可变事实字段 + latest_seq
- **增量变更响应**: 包含 change entries + 相关 blobs
  - 不传播 blob 的 thumbnail/resampled 状态；它们是服务端本地派生状态，不进入同步协议

### client

**投影 DB（仅 facts）**:
- `nodes`: server 结构 + sync_status, pin_level（本地状态）
- `blobs`: id, content_hash, size_bytes, mime, ext, needs_upload, created_at
  - 只存不可变事实字段；thumbnail/resampled 状态不属于客户端同步事实
  - 客户端逻辑：本地有原始内容时优先本地生成缩略图/resampled；本地没有时按 MIME 直接向服务端请求，失败则按后台重试处理
  - 本地缓存状态 **不存 DB**，从文件系统推导
- `pending_ops`: 离线操作队列
  - payload 使用共享协议类型：`Create(Node)` / `UpdateMetadata(NodeMetadataPatch)` / `Delete` / `Move`
  - `NodeMetadataPatch` 必须保留字段缺失、显式 `null`、显式赋值三种语义，避免 remark/rating 之类 nullable 字段在 push 时丢失“清空”语义
  - `Delete` / `Move` 额外记录 `base_seq`，用于检测“删祖先 vs 改后代”这类子树结构冲突
  - 纯本地新增子树若在首次同步前被删除，必须直接在本地回收：清掉对应 pending create/move/update、移除孤儿 blob 元数据，不生成 tombstone，也不向服务端发送 delete
- `sync_state`: key-value（sync_seq, bootstrap_done, force_bootstrap）

**BlobCache（文件系统即真相）**:
- 三个目录: `cache/thumbs/`, `cache/resampled/`, `cache/blobs/`
- 启动时扫描文件系统，构建 `RwLock<HashMap<String, LocalCacheState>>`（keyed by content_hash）
- 下载文件后更新内存 map
- 崩溃恢复：重启时文件系统扫描自动恢复正确状态
- 所有 blob 下载校验 content_hash

**NodeTree（内存索引）**:
- `HashMap<NodeId, ClientNode>` + `HashMap<Option<NodeId>, Vec<NodeId>>` + blob 信息
- 额外维护 blob -> node 的反向索引，避免 blob 相关判定在上层反复扫描/反复加锁
- 读操作 O(1)，写操作 write-through
- 节点 enrichment 包含计算字段：content_tier, effective_pin, cover_blob_id, pin_satisfied
- content_tier 从 BlobCache 内存 map 查询
- 像“按父节点列子节点”“校验 move 目标”“计算某个 blob 的最大有效 pin”这类组合查询必须收敛在 NodeTree 内部完成；调用方不要自己串多次 tree 查询

**应用服务层（client/services）**:
- node/blob/sync 业务逻辑放在服务层，HTTP handler 只负责 axum 参数提取与响应封装
- 后续若接入 iOS bridge、桌面端命令或其他本地调用入口，直接复用同一批服务函数，不再复制一套 handler 里的业务逻辑
- transport 层不得直接编排 DB/tree/cache 的多步业务流程；这类流程统一下沉到 service

**同步引擎**:
- `bootstrap()`: 全量拉取 nodes + blobs，存 DB，重建内存
  - bootstrap 快照是服务端权威视图；客户端必须清理快照中不存在的 `SyncStatus::Synced` 节点，避免 unrelated conflict 触发 `force_bootstrap` 后把旧节点残留在本地
  - `LocalOnly` / `ConflictLocal` 仍保留本地语义，不因 bootstrap 被直接抹掉
- `incremental_pull()`: 基于 change_log seq 分页拉取，携带 blob 元数据
- `push_blobs()`: 上传 needs_upload 的本地 blob
- `push_changes()`: 推送 pending_ops
  - 元数据冲突：服务端为准，同时在原位置旁边保留一个纯本地副本
  - delete 冲突：服务端为准，直接接受远端权威子树；不再额外复制到 `conflict/...`，因为远端内容本来就会在原位置保留/恢复
  - move 冲突或无效目标：服务端为准，同时把本地视角的子树落到纯本地 `conflict/...` 树下
  - 祖先 delete 入队前，必须先吞掉该子树上更早的 pending op；否则“先改子节点、再删祖先”会在同一客户端内部制造自冲突
  - 能自动保留的冲突会直接清理 pending；不能自动解释的拒绝才继续保留 pending
- `full_sync()`: push_blobs → push_changes → incremental_pull
  - 若结构冲突要求 authoritative 重建，则下一轮 pull 会强制退回 bootstrap 快照
- pull 完成后要做一次 pending reconcile：已经被服务端结果覆盖、或本地节点已消失/重新回到 Synced 的 op 必须自动清理，避免僵尸 pending_ops
- 所有网络操作：失败重试 + 指数退避

**冲突节点约束**:
- conflict 树节点使用 `ConflictLocal`，它们是纯本地对象
- 用户后续对 conflict 树的增删改移动仍然只影响本地，不会重新进入 pending_ops
- 随机一致性测试只比较 `SyncStatus::Synced` 的共享视图；`ConflictLocal` 允许在不同客户端存在不同内容

**Pin 下载**:
- 后台循环，扫描 pin_unsatisfied（effective_pin > content_tier 的文件）
- 图片 pin=Resampled → 直接尝试下载 resampled；若服务端尚未就绪则等待下一轮重试
- 非图片或 pin=Full → 下载 original
- 网络失败指数退避（5s → 120s）

**WebSocket 事件推送** (`/api/ws`):
- `nodes_changed { node_ids }`: 节点变更
- `sync_completed { summary }`: 同步完成
- `blob_cached { blob_id, tier }`: blob 下载到本地
- `pin_progress { pending, active }`: pin 下载进度

### client-webui

React 18 + TypeScript + Tailwind CSS

- WebSocket 连接 `/api/ws`，接收实时事件
- 事件驱动更新：收到 nodes_changed → 刷新相关节点列表
- 收到 blob_cached → 更新缓存状态指示灯
- 收到 sync_completed → 刷新当前视图
- 不再依赖手动刷新或计时器轮询

## 数据库

### Server

```sql
CREATE TABLE nodes (
    id BLOB PRIMARY KEY,
    parent_id BLOB REFERENCES nodes(id),
    name TEXT NOT NULL,
    node_type INTEGER NOT NULL,
    blob_id BLOB REFERENCES blobs(id),
    sort_order INTEGER NOT NULL DEFAULT 0,
    remark TEXT,
    tags TEXT NOT NULL DEFAULT '[]',
    rating INTEGER,
    version INTEGER NOT NULL DEFAULT 1,
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE blobs (
    id BLOB PRIMARY KEY,
    content_hash TEXT NOT NULL UNIQUE,
    size_bytes INTEGER NOT NULL,
    mime TEXT NOT NULL,
    ext TEXT NOT NULL,
    thumbnail_status INTEGER NOT NULL DEFAULT 0,  -- 0=none, 1=pending, 2=done
    resampled_status INTEGER NOT NULL DEFAULT 0,  -- 0=none, 1=pending, 2=done
    created_at INTEGER NOT NULL
);

CREATE TABLE change_log (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    node_id BLOB NOT NULL,
    change_type INTEGER NOT NULL,
    version INTEGER NOT NULL,
    changed_at INTEGER NOT NULL
);
```

### Client

```sql
CREATE TABLE nodes (
    id BLOB PRIMARY KEY,
    parent_id BLOB,
    name TEXT NOT NULL,
    node_type INTEGER NOT NULL,
    blob_id BLOB,
    sort_order INTEGER NOT NULL DEFAULT 0,
    remark TEXT,
    tags TEXT NOT NULL DEFAULT '[]',
    rating INTEGER,
    version INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0,
    sync_status INTEGER NOT NULL DEFAULT 0,
    pin_level INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE blobs (
    id BLOB PRIMARY KEY,
    content_hash TEXT NOT NULL UNIQUE,
    size_bytes INTEGER NOT NULL,
    mime TEXT NOT NULL,
    ext TEXT NOT NULL,
    needs_upload INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE pending_ops (
    op_id TEXT PRIMARY KEY,
    entity_id TEXT NOT NULL,
    op_type INTEGER NOT NULL,
    payload TEXT NOT NULL,
    base_version INTEGER,
  base_seq INTEGER,
    status INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE sync_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
```

## API

### Server

| 方法   | 路径                          | 说明                          |
|--------|-------------------------------|-------------------------------|
| GET    | /api/nodes/roots              | 根节点列表                    |
| GET    | /api/nodes/:id                | 获取节点                      |
| GET    | /api/nodes/:id/children       | 子节点列表(已排序)            |
| POST   | /api/nodes                    | 创建节点                      |
| PATCH  | /api/nodes/:id                | 更新元数据                    |
| POST   | /api/nodes/:id/move           | 移动节点                      |
| DELETE | /api/nodes/:id                | 软删除(递归)                  |
| GET    | /api/search                   | 搜索(name/tag/rating)         |
| POST   | /api/import                   | 服务端目录导入                |
| PUT    | /api/blobs/:id                | 上传 blob                     |
| GET    | /api/blobs/:id                | 下载原始 blob                 |
| GET    | /api/blobs/:id/thumbnail      | 缩略图                        |
| GET    | /api/blobs/:id/resampled      | resampled                     |
| GET    | /api/bootstrap/tree           | 全量快照                      |
| GET    | /api/sync/changes             | 增量变更(?since=&limit=)      |
| POST   | /api/sync/push                | 推送本地变更                  |

### Client

| 方法   | 路径                          | 说明                          |
|--------|-------------------------------|-------------------------------|
| GET    | /api/nodes/roots              | 根节点列表                    |
| GET    | /api/nodes/:id                | 获取节点                      |
| GET    | /api/nodes/:id/children       | 子节点列表(已排序)            |
| POST   | /api/nodes                    | 创建节点                      |
| PATCH  | /api/nodes/:id                | 更新元数据                    |
| POST   | /api/nodes/:id/move           | 移动节点                      |
| DELETE | /api/nodes/:id                | 软删除(递归)                  |
| PATCH  | /api/nodes/:id/pin-level      | 设置 pin 级别（本地状态）     |
| GET    | /api/search                   | 本地搜索                      |
| GET    | /api/tags                     | 所有标签                      |
| GET    | /api/blobs/:id                | 本地原始文件                  |
| GET    | /api/blobs/:id/thumbnail      | 缩略图（未缓存时代理服务端）  |
| GET    | /api/blobs/:id/resampled      | resampled（未缓存时代理）     |
| POST   | /api/import                   | 本地目录导入                  |
| POST   | /api/sync/trigger             | 触发双向同步                  |
| GET    | /api/sync/status              | 同步状态                      |
| WS     | /api/ws                       | WebSocket 事件流              |

### WebSocket 事件

```json
{"type": "nodes_changed", "node_ids": ["..."]}
{"type": "sync_completed", "summary": {...}}
{"type": "blob_cached", "blob_id": "...", "tier": "thumbnail|resampled|full"}
{"type": "pin_progress", "pending": 5, "active": true}
```

## 重构计划

### Phase 1: 基础层（domain + server + client storage）
- domain crate: 纯类型
- server: DB schema + blob_store + DB 层 + 完整 HTTP API
- client: DB schema + BlobCache（文件系统扫描）+ DB 层 + NodeTree
- server API 测试

### Phase 2: 同步引擎
- bootstrap, incremental_pull, push_blobs, push_changes, full_sync
- hash 校验 + 重试 + 指数退避
- pin 下载引擎
- 同步测试（bootstrap + incremental + multi-client + random）

### Phase 3: 客户端 API + WebSocket + WebUI
- 客户端 HTTP API + WebSocket 事件推送
- WebUI 重写：WebSocket 驱动状态更新
- 导入功能
- 文件夹封面按当前排序方式动态计算

### Phase 4: 全面测试 + iOS 准备
- 移植所有现有测试场景（边界情况全部保留）
- 新增边界测试：相同 blob 多 node、各种文件类型、网络失败恢复
- 客户端核心抽离为 library crate
- Tauri Mobile 集成评估

## iOS 部署路径

当前: server ←HTTP→ client(独立进程) ←HTTP→ WebUI(浏览器)

目标: server ←HTTP→ client(in-process lib) ←local→ WebUI(WKWebView)

使用 Tauri Mobile 打包：Rust client 作为 in-process library，WebUI 跑在 OS WebView 中。客户端核心逻辑保持为独立 library，HTTP 层只是可替换的薄壳。

## 关键决策

### 三级内容

| 级别       | 格式       | 生成         | 适用类型     |
|------------|------------|--------------|-------------|
| thumbnail  | WebP 300px | 后台自动生成 | 图片、视频   |
| resampled  | WebP 1280px| 后台自动生成 | 仅图片       |
| original   | 原始       | 不变换       | 所有         |

### 软删除
Node `deleted` 标记，递归删除为每个后代写 change_log，确保增量同步覆盖。

### 版本冲突
Push 携带 base_version，服务端检查一致性。冲突策略: server-wins。

- `Conflict`: 服务端明确给出冲突版本，客户端丢弃该 op，并在后续 pull 中接受服务端版本
- `Rejected`: 不是版本冲突，而是当前请求无法应用（如节点已不存在、payload 非法）；客户端不能直接丢弃，必须等后续 reconcile 判定该 op 是否已被服务端状态覆盖

### Pin 继承
文件夹 pin_level 作为子节点的继承基准。`effective_pin_level` 向上遍历祖先链计算，深层设置覆盖浅层。
