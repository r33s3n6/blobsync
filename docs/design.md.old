# 分层同步文件系统设计

## 1. 文档定位

本文档描述问题背景、设计目标、核心取舍与第一阶段方案。

它不是逐字段冻结的实现契约。实际实现应以 `docs/architecture.md` 为准；当实现为了简化复杂度、提高可维护性而调整方案时，应优先更新架构文档，再回写本文档。

---

## 2. 问题定义

目标是构建一个面向图片为主的数据集的多端同步系统，以及文件查看浏览等，类似于画集查看器。其关键特征是：

- 云端需要持久保存数据
- 客户端不希望全量同步文件内容
- 目录树和文件索引应能快速可见
- 文件内容通常稳定，metadata 更容易变化
- 一些固有元数据应该直接保存在数据库中，例如remark, tags, rating
- 目录整体移动比单文件移动更常见
- 服务端可能需要提供 resample 版本
- 第一优先级平台是webui/ios, 由于ios开发周期长，先实现webui,考虑到ios app可以使用web渲染，所以需要考虑webui和ios的兼容性，最好能一套代码到处使用，比如使用react native

因此，这不是一个“把整个文件系统镜像到每个端”的问题，而更像：

- 同步一棵目录树
- 同步一组稳定身份的文件记录
- 在需要时传输对应的 blob 内容
- 在离线场景下重放本地操作

webui的设计反而更偏产品，底层的文件同步只是为了产品多端同步需求而产生。

---

## 3. 目标与非目标

### 3.1 目标

第一阶段目标：

- 云端维护目录树、文件索引、blob 存储
- 客户端维护本地 metadata projection
- 目录树和文件基础索引可整体同步
- blob 按需上传、按需下载（通常是以一个文件夹为单位下载所有内容）
- 支持新增、重命名、移动、删除、metadata 更新
- 支持离线操作与后续重放
- 支持快照重建与增量同步

### 3.2 非目标

当前阶段不追求：

- 通用云盘或 WebDAV 能力
- 复杂多人协作
- 实时协同编辑
- CRDT
- 无限版本历史
- 首次同步时的激进自动合并

---

## 4. 核心设计结论

### 4.1 同步的是业务对象，不是 SQLite 文件
这是最重要的边界。

本地 SQLite 只是客户端 projection 和同步状态容器，不应被当成同步主体。

### 4.2 metadata 与 blob 分层
系统分成两条主线：

1. 目录树与文件索引同步
2. blob 内容传输

二者可以相互关联，但不应强绑定。

### 4.3 stable id 优先于路径
folder / file 的逻辑身份应使用稳定 ID。

这样 rename / move 才能被建模为属性修改，而不是“删除再创建”。

### 4.4 增量同步常态化，快照重建兜底
常态依赖 change log + cursor。
当 cursor 失效或客户端离线过久时，回退到 snapshot rebuild，而不是无限追长日志。

### 4.5 离线能力建立在 pending operations 之上
本地操作必须持久化为待重放的操作队列；它是离线能力的核心，而不是附加优化。

---

## 5. 推荐系统结构

### 5.1 服务端
服务端维护两类核心状态：

#### Metadata Store
保存：

- folder / file 实体
- 树结构
- 版本号
- tombstone
- change log
- cursor 相关信息

#### Blob Store
保存：

- 原始文件内容
- resample 内容
- blob 元信息与定位信息

### 5.2 客户端
客户端维护两类本地状态：

#### Projection DB
保存：

- 远端树与文件索引的本地投影
- 本地同步状态
- pending operations
- cursor / sync state
- 缓存索引

#### Local Blob Cache
保存：

- 已下载 blob
- 本地待上传文件内容
- 缩略图或 resample 内容

关键原则：缓存目录不是同步真相来源，Projection DB 才是。

---

## 6. 领域模型建议

### 6.1 Folder （我觉得可以和file合并成一个表，本质上他们的差别只是文件夹多一个thumbnail_id, sort; file多一个blob_id. 其他的元数据都会是一样的，例如remark, tags, rating)
建议最小字段：

- `id`
- `parent_id`
- `name`
- `attrs`
- `version`
- `deleted`
- `updated_at`
- ...


### 6.3 Blob
建议最小字段：

- `id`
- `content_hash` 可以直接使用hash索引，这样origin key也可以省略
- `size_bytes`
- `mime`
- `origin_key`
- `resample_key`

### 6.4 PendingOperation
建议最小字段：

- `op_id`
- `entity_type`
- `entity_id`
- `op_type`
- `payload`
- `base_version`
- `depends_on`
- `status`
- `retry_count`
- `created_at`

这里比早期草稿更强调：

- `blob` 是独立对象
- `pending operation` 需要显式状态与依赖
- 扩展属性优先聚合到 `attrs`

---

## 7. 同步模型

## 7.1 Metadata Sync
同步内容：

- 目录树结构
- 文件索引
- metadata
- version
- tombstone

特点：

- 轻量
- 支撑 UI
- 可 bootstrap
- 可增量拉取

## 7.2 Blob Transfer
同步内容：

- 原始文件内容
- 可选 resampled 内容

特点：

- 按需下载
- 上传前协商去重
- 与 metadata 更新解耦

## 7.3 Pending Ops Replay
同步内容：

- 本地离线期间形成的 create / move / rename / delete / update / attach blob 等操作

特点：

- 持久化
- 可重试
- 可恢复
- 可在 snapshot rebuild 后继续重放

---

## 8. 首次同步与重建策略

### 8.1 云端已有，本地为空
- 拉取完整索引快照
- 本地建立 projection
- 所有内容默认标记为 `NotDownloaded`
- 用户访问时按需下载 blob

### 8.2 本地已有，云端为空
- 扫描导入根目录
- 建立 folder / file 记录
- 上传缺失 blob
- 提交 metadata
- 本地切换为已同步状态

### 8.3 双边都有数据
第一阶段不做激进自动合并。

推荐策略：

- 先拉取云端完整索引
- 将本地额外内容导入到独立根目录
- 例如 `Imported from device/<date>`

这比试图“聪明地猜测合并”更安全，也更容易维护。

### 8.4 长时间离线后的重建
- 拉取完整快照
- 重建本地云端投影
- 保留 pending ops 和本地缓存
- 重新校正依赖关系
- 上传 pending ops
- 最后再做一次增量同步收尾

---

## 9. 冲突策略

第一阶段采用简单可解释策略，不追求完美自动合并。

### 推荐规则

- `rename vs rename`：last-write-wins 或标记冲突
- `rename vs move`：自动合并
- `move vs move`：固定使用 server-wins 或 last-write-wins
- `delete vs update`：tombstone 优先

关键原则：

- 冲突规则必须固定
- 冲突规则必须容易测试
- 少数复杂场景宁可显式暴露，也不要隐藏复杂推断

---

## 10. 本地数据设计方向

本地数据库的目标是支撑同步与 UI，而不是成为另一套抽象过度的领域系统。

建议至少包含：

- `folders`
- `files`
- `blobs`
- `blob_cache_entries`
- `pending_operations`
- `sync_state`

数据库中的 enum 建议优先存整数编码，而不是文本。

状态设计尽量收敛为少数几个核心 enum：

- `sync_status`
- `content_status`
- `op_status`

避免大量重叠状态位互相推导不清。

---

## 11. blob 传输设计

### 11.1 上传
推荐流程：

1. 客户端提交 upload-plan
2. 服务端返回哪些 blob 已存在、哪些需要上传
3. 客户端并发上传缺失 blob
4. 上传完成后再提交 file metadata 变更

### 11.2 下载
推荐流程：

1. 用户访问或目录被 pin
2. 查询本地 projection 与 cache index
3. 缺失则加入下载队列
4. 下载完成后更新 `content_status`

### 11.3 连接模型
推荐：

- 控制面单流或常规请求流
- 数据面多路并发，使用HTTP2/3之类的复用连接

不建议把大量 blob 传输强行塞进单一串行大流。

---

## 12. 服务端接口方向

第一阶段建议至少提供：

- `GET /bootstrap/tree`
- `GET /sync?cursor=...`
- `POST /upload-plan`
- `PUT /blobs/{blob_id}` 或 `POST /blobs`
- `GET /blobs/{blob_id}`
- `POST /changes/batch`

这些接口已经足够支撑：

- 首次同步
- 快照重建
- 增量同步
- 本地离线操作上传
- blob 按需上传下载

---

## 13. 技术选型建议

### 13.1 Rust 的位置
推荐：

- 服务端使用 Rust
- 客户端同步核心使用 Rust
- iOS UI 与系统集成使用 Swift / SwiftUI

Rust 适合承载：

- 领域模型
- 协议模型
- 同步状态机
- 冲突规则
- blob 调度逻辑

### 13.2 Web
未来 Web 端可复用：

- 领域模型
- 协议格式
- 一部分同步状态机

但不要为了未来 Web 端，提前把 native runtime 抽象得过重。


## 14 模块划分建议
注意以下模块划分只是初步设计，不需要严格遵守，因为有的时候划分的太细反而不方便，可以合并成一个crate反而更舒服

### 14.1 `domain_core`
包含：

- entity types
- ids
- attrs
- protocol models
- validation
- serialization

不包含：

- SQLite
- HTTP client/server
- 本地文件系统访问

### 14.2 `sync_engine`
包含：

- bootstrap apply
- incremental apply
- pending ops planning / replay
- conflict detection
- state transition rules

它应依赖抽象接口，不直接依赖具体平台 runtime。


### 14.3 `native_runtime`
包含：

- SQLite adapter
- local file cache
- background tasks
- HTTP transport

另外，由于ios开发比较麻烦，我们初期实现一个native_runtime后，实现一个client webui，这样可以快速调试，并且，web也可以嵌入ios中

### 14.4 webui
需要支持以下内容
- 对文件夹、文件，打remark, rating, tags
- 移动、重命名、删除文件
- 新建文件夹
- 对于文件夹，支持选择排序方式并持久化（length first, dictionary, remark, rating)
- 文件夹显示封面, 以内部排序方式的第一张图片作为封面
- 视频播放
- 图片浏览，要求支持两种浏览方式，分页和滚动，分页是左右一次翻一页，滚动时上下无限滚动，并且支持从中间开始，即点第十张图片则从第十张的地方开始，可以上下滑。
- 图片浏览时，支持动态rating和删除，并在适当位置标注顺序，例如第n/m页
- 支持导入文件夹，压缩包
- 支持搜索文件夹、tag(最好能列出所有)、remark、或搜索所有带星级的，并且搜索结果支持排序，例如按照创建时间、星级等
- 同步支持：
    - 默认不同步，可以标记某个文件夹总是同步
    - 本地导入的文件夹默认保存在本地，原始图片
    - 云端同步的文件夹默认同步选项是缩略图，
    - 允许调整文件夹同步策略（缩略图/原图）（总是在本地/按需/不同步）

注意这些内容不一定要直接全部实现在web层，很多可以放在native runtime，因为大概率其他端也需要复刻所有逻辑。



---

## 14. 第一阶段实现优先级

建议顺序：

1. 定义领域模型与协议
2. 定义本地/云端 SQLite 表结构
3. 实现 bootstrap tree
4. 实现 incremental sync
5. 实现 pending ops replay
6. 实现 upload-plan 与 blob 传输
7. 实现冷/热同步状态机
8. webui

---

## 15. 总结

本系统的核心不是做“传统文件系统镜像同步”，而是构建一个：

**以目录树和文件元数据为中心、以 blob 按需传输为补充、支持离线操作与多端扩展的同步系统。**

第一阶段最重要的不是功能最全，而是把以下事情做对：

- 边界清晰
- 状态收敛
- 失败可恢复
- 文档与实现一致
- 不为未来假想复杂度过早买单
