# blobsync

本地优先的媒体文件同步管理系统。三层架构：Server（云端）→ Client（本地 Rust 守护进程）→ WebUI（浏览器 SPA）。

## 依赖

- Rust（stable）
- Node.js 18+
- ffmpeg（视频缩略图生成，可选）

## 启动

### 1. Server（云端）

```bash
DATA_DIR=run/data cargo run -p server
```

默认监听 `0.0.0.0:3000`，数据存储于 `./data/`（自动创建）。

### 2. Client（本地）

```bash
CLIENT_DATA_DIR=run/clidata SERVER_URL=http://127.0.0.1:3000 cargo run -p client
```

默认监听 `127.0.0.1:3001`，本地 SQLite 和 blob 缓存存储于 `./client-data/`（自动创建）。

### 3. WebUI（开发模式）

```bash
cd client-webui
npm install
npm run dev
```

浏览器打开 `http://localhost:5174`，API 请求自动代理到本地 Client（3001 端口）。

### WebUI（生产构建）

```bash
cd client-webui
npm run build
```

产物输出到 `client-webui/dist/`，由 Client 静态托管（访问 `http://localhost:3001`）。

## 测试

```bash
cargo test
```

运行全部单元测试和集成测试（server 16 个 + client 10 个）。

## 项目结构

```
crates/
├── domain/       # 纯领域类型，零 IO 依赖
├── server/       # 云端 API + SQLite + blob 存储 + 变体生成
└── client/       # 本地守护进程：投影 DB + 三级缓存 + 双向同步 + 本地 API
client-webui/     # React + Vite + Tailwind
docs/
├── architecture.md   # 系统架构详细说明
└── design.md         # 设计决策
```
