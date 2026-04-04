# Architecture

## 整体架构

三层结构：**Server** → **Client** → **Client WebUI**。

- **Server**：云端持久化，全量数据源，提供同步 API。
- **Client**：本地 Rust 二进制，投影数据库 + 三级 blob 缓存 + 双向同步引擎，提供本地 HTTP API。
- **Client WebUI**：React SPA，连接本地 Client，离线可用。

```
┌─────────────────────────────────┐
│  Client WebUI (React+Tailwind)  │
│       localhost:5174            │
└────────────┬────────────────────┘
             │  HTTP /api
┌────────────▼────────────────────┐
│  Client (Rust)                  │
│  - 本地 SQLite 投影数据库       │
│  - 三级缓存 (thumbs/resampled/ │
│    blobs)                       │
│  - 双向同步引擎 (push+pull)    │
│       localhost:3001            │
└────────────┬────────────────────┘
             │  HTTP /api (reqwest, 连接复用)
┌────────────▼────────────────────┐
│  Server (Rust)                  │
│  - SQLite 完整数据库 + change_log│
│  - blob 存储 + 变体生成         │
│       0.0.0.0:3000              │
└─────────────────────────────────┘
```

## 模块结构

```
crates/
├── domain/     # 纯类型，零 IO 依赖
├── server/     # 云端 HTTP API + SQLite + blob 存储 + 变体生成
└── client/     # 本地客户端：投影 DB + 三级缓存 + 双向同步 + 本地 API
client-webui/   # React + Vite + Tailwind（连接本地 client）
```

### domain

纯领域类型，不依赖任何运行时。

- **ID**: `NodeId`, `BlobId`，基于 UUID v7（时间有序 + 全局唯一）
- **Node**: 统一 folder 和 file 的核心实体，通过 `NodeType` 区分
- **Blob**: 独立内容对象，content_hash 去重。含 `ext`（文件扩展名）、`thumbnail_key`、`resampled_key`
- **同步枚举**:
  - `SyncStatus`: Synced / LocalOnly / Modified / PendingDelete
  - `CacheTier`: None / Resampled / Full —— 统一枚举，同时用于 `content_tier`（实际缓存级别）和 `pin_level`（期望最低级别）。pin_level 为 None 时表示"继承父级"，根节点默认无 pin。深层设置覆盖浅层
- **排序**: `sort_nodes()` 纯函数，文件夹始终在前

### server

云端 HTTP API 服务 + 数据持久化。

- 框架: axum + tokio
- 数据库: SQLite (sqlx, embedded migrations)
  - ID 列: BLOB (16 字节 UUID v7 原始字节)
  - 时间戳列: INTEGER (Unix 毫秒 i64)
- **change_log**: 每次节点增删改移写入变更序列，支持增量同步
- **Blob 存储**: 文件系统 content-hash 二级目录寻址
- **变体生成**: 上传/导入时**后台任务**自动预生成 thumbnail (300px 长边, 保持纵横比, WebP) 和 resampled (1280px 长边, WebP)
  - 图片: image crate 在阻塞线程中生成；thumbnail 使用 `resize`（保持纵横比），不做方形裁剪
  - 视频: 通过 ffmpeg CLI 提取第 1 秒画面生成缩略图
  - 生成在 `tokio::spawn` 后台任务中，不阻塞上传/同步响应
- 同步 API: bootstrap（全量快照）+ 增量拉取 + push 推送

### client

本地 Rust 客户端，核心组件。

- **投影数据库**: SQLite，与 server 结构一致 + content_tier/pin_level 扩展
  - ID 列: BLOB (16 字节)，时间戳列: INTEGER (i64 毫秒)
- **内存节点树** (`NodeTree`):
  - 启动时从 DB 加载全部活跃节点到 `HashMap<NodeId, ClientNode>`
  - children 索引 `HashMap<Option<NodeId>, Vec<NodeId>>`，O(1) 查子节点
  - blob mime 缓存 + 缩略图可用性索引
  - 文件夹封面在内存中计算，无 N+1 查询
  - `effective_pin_level(id)`: 向上遍历祖先链计算有效 pin（None=继承父级）
  - `list_pin_unsatisfied()`: 扫描所有文件节点，找出 effective_pin > content_tier 的
  - 读操作全部从内存返回（`std::sync::RwLock`），写操作 write-through 到 DB 后更新内存
  - 同步完成后重新加载
- **三级 blob 缓存**:
  - `thumbs/` — 缩略图 (300px max, WebP)
  - `resampled/` — 1280px 长边 WebP，云端 pin 默认拉取此级别
  - `blobs/` — 原始文件，本地导入自动保留
- **懒加载缩略图**: 客户端不在 bootstrap 时全量下载。thumbnail/resampled 端点缓存未命中时透明代理服务端（服务端已预生成）
- **封面图**: 文件夹封面由内存树 `compute_cover()` 计算，始终尝试请求缩略图 URL（让客户端/服务端按需处理）
- **导入**: 扫描本地目录，创建节点 + blob + 缩略图 + resampled，标记 CacheTier::Full（content_tier 和 pin_level 均设为 Full）
- **双向同步引擎**:
  - `bootstrap()` — 全量拉取（仅元数据，不下载缩略图）
  - `incremental_pull()` — 基于 change_log seq 增量拉取
  - `push_changes()` — 推送 pending_ops 到服务端
  - `full_sync()` — push → pull 完整流程
  - `download_resampled()` / `download_original()` — 按需下载内容
  - `status()` — 查询同步状态，包括检测服务端是否有未拉取变更（remote_pending）
- **Pin 下载引擎** (`pin_download`):
  - 后台循环任务，周期性扫描 `list_pin_unsatisfied()` 并逐个下载
  - 启动时自动恢复未完成的下载（上次断网/关闭导致的）
  - 网络失败时指数退避重试（5s → 120s）
  - `PinDownloadState`: 共享原子计数器，追踪 pending 数量和 active 状态
  - `trigger_pin_download()`: 设置 pin 或同步完成后立即触发一次扫描
- **HTTP 客户端**: reqwest + 连接池复用（OnceLock 单例）
- **本地 API**: axum HTTP 服务，供 client-webui 调用

### client-webui

React 18 + TypeScript + Tailwind CSS SPA。连接本地 client（localhost:3001）。

- 画廊网格、图片浏览器、元数据编辑、搜索、导入、同步触发
- 同步完成 toast 通知，工具栏显示远端待拉取变更数
- 排序切换自动持久化到当前文件夹的 sort_order
- 同步状态 badge：绿色=有本地内容，灰色=仅远端（未 pin），蓝色=已 pin 待下载

## 关键决策

### 三级内容模型

| 级别       | 格式  | 用途                     | 生成时机          |
|------------|-------|--------------------------|-------------------|
| thumbnail  | WebP  | 文件夹封面、列表预览      | 上传/导入时自动生成 |
| resampled  | WebP  | 默认查看、云端 pin 默认级 | 上传/导入时自动生成 |
| original   | 原始  | 完整源文件                | 不变换             |

- 图片：thumbnail + resampled 均自动生成
- 视频：仅生成 thumbnail（通过 ffmpeg 提取帧），无 resampled
- 其他类型：不生成变体
- Blob 记录 `ext` 字段（文件扩展名），不可变更

### 存储格式优化

SQLite 中 UUID 存储为 BLOB (16 字节) 而非 TEXT (36 字节)，时间戳存储为 INTEGER (i64 毫秒) 而非 TEXT。
原因：减少存储空间、避免 UTF-8 文本比较开销、消除解析 overhead（域层仍使用 `Uuid` 和 `DateTime<Utc>`，转换只在 DB 边界发生）。

### 懒加载缩略图

缩略图不在 bootstrap 阶段批量下载，改为客户端 thumbnail 端点在缓存未命中时从服务端透明代理。
原因：首次同步更快，只下载用户实际浏览的内容。

### 内存节点树

客户端维护 `NodeTree`（`RwLock<TreeData>`），读操作不走 DB：
- 消除 N+1 问题（封面查询、缩略图检查）
- list_roots / list_children / get / search 全为 O(1)/O(k)
- write-through：DB 先更新，成功后更新内存
- 同步完成后完整重载

### 本地导入 vs 云端 pin

- 本地导入：content_tier=Full, pin_level=Full（保留原始副本）
- 云端 pin：默认 pin_level=None（继承父级，根默认=无 pin），可提升为 Resampled 或 Full
- 文件夹 pin_level 作为子节点的继承基准，深层设置覆盖浅层
- 设置 pin 后自动触发后台下载，启动时自动恢复

### Node 统一模型

folder 和 file 同表，`node_type` 区分。
- folder: `sort_order`、`pin_level`（作为子节点默认 pin 级别）
- file: `blob_id`、`content_tier`、`pin_level`
- 共享: `remark`, `tags`, `rating`, `pin_level`

### Blob 独立

Blob 与 Node 解耦，content_hash 去重。
存储路径: `blobs/ab/cd/abcdef...`
变体存储: `thumbnail_key` 和 `resampled_key` 指向独立路径。

### 变更追踪

- 服务端 `change_log` 表：每次 insert/update/delete/move 写入 seq（自增），记录 node_id + change_type + version
- 客户端 `pending_ops` 表：本地操作排队，push 时发送到服务端
- 增量同步：客户端维护 `sync_seq` 游标，只拉取 seq > 游标 的变更

### 版本冲突

Push 时携带 `base_version`，服务端检查版本一致性。冲突时返回 conflict_version。
客户端处理冲突策略：**服务端优先**。冲突的 op 标记完成，本地 sync_status 重置为 Synced，后续 pull 覆盖本地数据。

### 软删除

Node 通过 `deleted` 标记，不物理移除。递归删除时为每个后代节点记录 change_log 条目，确保客户端增量拉取能感知所有被删节点。

## Server API

RESTful JSON，前缀 `/api/`。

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
| POST   | /api/upload                   | multipart 上传                |
| POST   | /api/import                   | 服务端目录导入                |
| GET    | /api/blobs/:id                | 下载原始 blob                 |
| GET    | /api/blobs/:id/thumbnail      | 缩略图 (300px, WebP)         |
| GET    | /api/blobs/:id/resampled      | resampled (1280px, WebP)     |
| GET    | /api/bootstrap/tree           | 全量快照(nodes+blobs+latest_seq) |
| GET    | /api/sync/changes             | 增量变更(?since=&limit=)      |
| POST   | /api/sync/push                | 推送本地变更                  |

## Client API

本地 HTTP，前缀 `/api/`，默认 `127.0.0.1:3001`。

| 方法   | 路径                          | 说明                          |
|--------|-------------------------------|-------------------------------|
| GET    | /api/nodes/roots              | 根节点列表                    |
| GET    | /api/nodes/:id                | 获取节点                      |
| GET    | /api/nodes/:id/children       | 子节点列表(已排序)            |
| POST   | /api/nodes                    | 创建节点                      |
| PATCH  | /api/nodes/:id                | 更新元数据                    |
| POST   | /api/nodes/:id/move           | 移动节点                      |
| DELETE | /api/nodes/:id                | 软删除(递归)                  |
| PATCH  | /api/nodes/:id/sync-policy    | 设置同步策略                  |
| GET    | /api/search                   | 本地搜索                      |
| GET    | /api/tags                     | 所有标签列表                  |
| GET    | /api/blobs/:id                | 从本地缓存下载原始文件        |
| GET    | /api/blobs/:id/thumbnail      | 本地缩略图 (WebP)            |
| GET    | /api/blobs/:id/resampled      | 本地 resampled (WebP)        |
| POST   | /api/import                   | 本地目录导入                  |
| POST   | /api/sync/trigger             | 触发双向同步(push+pull)       |
| GET    | /api/sync/status              | 同步状态                      |

## 数据目录

### Server
```
data/
├── blobsync.db    # SQLite（含 nodes, blobs, change_log 表）
└── blobs/         # blob 文件 + thumbnail/resampled 变体
```

### Client
```
client-data/
├── client.db      # 投影数据库（含 content_tier/pin_level/sync_policy/pending_ops/sync_state）
└── cache/
    ├── blobs/     # 原始文件缓存
    ├── resampled/ # resampled 缓存 (1280px, WebP)
    └── thumbs/    # 缩略图缓存 (300px, WebP)
```
