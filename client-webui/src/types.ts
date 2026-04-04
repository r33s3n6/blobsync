export type NodeId = string;
export type BlobId = string;

export type NodeType = 'Folder' | 'File';

export type SortOrder =
    | 'NameAsc'
    | 'NameDesc'
    | 'CreatedAtAsc'
    | 'CreatedAtDesc'
    | 'RatingDesc'
    | 'SizeAsc'
    | 'SizeDesc';

export type SyncStatus = 'Synced' | 'LocalOnly' | 'Modified' | 'PendingDelete' | 'ConflictLocal';

/// 统一缓存层级，同时用于 content_tier 和 pin_level
export type CacheTier = 'None' | 'Resampled' | 'Full';

export interface ClientNode {
    id: NodeId;
    parent_id: NodeId | null;
    name: string;
    node_type: NodeType;
    blob_id: BlobId | null;
    sort_order: SortOrder;
    remark: string | null;
    tags: string[];
    rating: number | null;
    version: number;
    deleted: boolean;
    created_at: string;
    updated_at: string;
    sync_status: SyncStatus;
    content_tier: CacheTier;
    pin_level: CacheTier;
    /// 计算后的有效 pin（继承父级）
    effective_pin: CacheTier;
    /// pin 是否已满足（文件：有足够缓存；文件夹：所有子文件满足）
    pin_satisfied: boolean;
    has_thumbnail: boolean;
    cover_blob_id: BlobId | null;
}

export interface SyncSummary {
    synced_nodes: number;
    synced_blobs: number;
    pending_ops: number;
    server_connected: boolean;
    remote_pending: number;
    pin_downloads_pending: number;
    pin_downloading: boolean;
}

