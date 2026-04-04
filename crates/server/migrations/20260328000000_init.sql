-- 节点表：统一文件夹和文件
CREATE TABLE IF NOT EXISTS nodes (
    id BLOB PRIMARY KEY NOT NULL,       -- UUID v7 (16 bytes)
    parent_id BLOB,
    name TEXT NOT NULL,
    node_type INTEGER NOT NULL,         -- 0=folder, 1=file
    blob_id BLOB,                       -- 文件引用的 blob
    sort_order INTEGER NOT NULL DEFAULT 0,
    remark TEXT,
    tags TEXT NOT NULL DEFAULT '[]',    -- JSON 数组
    rating INTEGER,
    version INTEGER NOT NULL DEFAULT 1,
    deleted INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,        -- Unix 毫秒
    updated_at INTEGER NOT NULL         -- Unix 毫秒
);

CREATE INDEX IF NOT EXISTS idx_nodes_parent ON nodes(parent_id) WHERE deleted = 0;

-- blob 元数据
CREATE TABLE IF NOT EXISTS blobs (
    id BLOB PRIMARY KEY NOT NULL,       -- UUID v7 (16 bytes)
    content_hash TEXT NOT NULL UNIQUE,
    size_bytes INTEGER NOT NULL,
    mime TEXT NOT NULL,
    ext TEXT NOT NULL DEFAULT '',        -- 文件扩展名（不含点号）
    thumbnail_status INTEGER NOT NULL DEFAULT 0,   -- 0=none, 1=pending, 2=done
    resampled_status INTEGER NOT NULL DEFAULT 0,   -- 0=none, 1=pending, 2=done
    created_at INTEGER NOT NULL         -- Unix 毫秒
);

-- 变更日志，为增量同步服务
CREATE TABLE IF NOT EXISTS change_log (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    node_id BLOB NOT NULL,
    change_type INTEGER NOT NULL,       -- 0=create, 1=update, 2=delete, 3=move
    version INTEGER NOT NULL,
    changed_at INTEGER NOT NULL         -- Unix 毫秒
);
