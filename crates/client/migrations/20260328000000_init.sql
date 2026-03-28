-- 客户端投影数据库

-- 节点表：与服务端结构一致 + 客户端扩展字段
-- content_tier 不再存储，由 blobs.has_* 动态推断
CREATE TABLE IF NOT EXISTS nodes (
    id BLOB PRIMARY KEY NOT NULL,       -- UUID v7 (16 bytes)
    parent_id BLOB,
    name TEXT NOT NULL,
    node_type INTEGER NOT NULL,         -- 0=folder, 1=file
    blob_id BLOB,
    sort_order INTEGER NOT NULL DEFAULT 0,
    remark TEXT,
    tags TEXT NOT NULL DEFAULT '[]',
    rating INTEGER,
    version INTEGER NOT NULL DEFAULT 1,
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,        -- Unix 毫秒
    updated_at INTEGER NOT NULL,        -- Unix 毫秒
    -- 客户端扩展
    sync_status INTEGER NOT NULL DEFAULT 0,     -- 0=synced, 1=local_only, 2=modified, 3=pending_delete
    pin_level INTEGER NOT NULL DEFAULT 0        -- 0=none, 1=resampled, 2=full（文件夹和文件均可设置）
);

CREATE INDEX IF NOT EXISTS idx_nodes_parent ON nodes(parent_id) WHERE deleted = 0;
CREATE INDEX IF NOT EXISTS idx_nodes_sync ON nodes(sync_status) WHERE deleted = 0;

-- blob 元数据：含本地缓存状态（替代原 blob_cache 表）
-- 路径由 content_hash 动态推算，无需存储
CREATE TABLE IF NOT EXISTS blobs (
    id BLOB PRIMARY KEY NOT NULL,       -- UUID v7 (16 bytes)
    content_hash TEXT NOT NULL UNIQUE,
    size_bytes INTEGER NOT NULL,
    mime TEXT NOT NULL,
    ext TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,        -- Unix 毫秒
    has_original INTEGER NOT NULL DEFAULT 0,   -- 本地原始文件是否存在
    has_resampled INTEGER NOT NULL DEFAULT 0,  -- 本地 resampled (webp) 是否存在
    has_thumbnail INTEGER NOT NULL DEFAULT 0,  -- 本地缩略图 (webp) 是否存在
    needs_upload INTEGER NOT NULL DEFAULT 0    -- 本地导入待上传到服务端
);

-- 待同步操作队列
CREATE TABLE IF NOT EXISTS pending_ops (
    op_id TEXT PRIMARY KEY NOT NULL,
    entity_id TEXT NOT NULL,
    op_type INTEGER NOT NULL,   -- 0=create, 1=update, 2=delete, 3=move
    payload TEXT NOT NULL DEFAULT '{}',
    base_version INTEGER,
    status INTEGER NOT NULL DEFAULT 0,  -- 0=pending, 1=in_progress, 2=done, 3=failed
    retry_count INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL -- Unix 毫秒
);

CREATE INDEX IF NOT EXISTS idx_ops_status ON pending_ops(status);

-- 同步游标和配置（key-value）
CREATE TABLE IF NOT EXISTS sync_state (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
