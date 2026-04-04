use serde::Serialize;
use tokio::sync::broadcast;

/// blob 缓存变更的具体层级
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobCacheTier {
    Thumbnail,
    Resampled,
    Full,
}

/// WebSocket 事件类型
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "data")]
pub enum WsEvent {
    /// 节点数据变更（增删改移）
    NodesChanged { node_ids: Vec<String> },
    /// 同步完成
    SyncCompleted,
    /// blob 缓存状态变化（下载完成等）
    BlobCached {
        blob_id: String,
        tier: BlobCacheTier,
    },
    /// pin 下载进度
    PinProgress { pending: i64, active: bool },
}

/// 广播器：所有 WebSocket 连接共享
#[derive(Clone)]
pub struct Broadcaster {
    tx: broadcast::Sender<String>,
}

impl Broadcaster {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self { tx }
    }

    /// 发送事件（序列化为 JSON）
    pub fn send(&self, event: WsEvent) {
        if let Ok(json) = serde_json::to_string(&event) {
            // 无接收者时忽略错误
            let _ = self.tx.send(json);
        }
    }

    /// 订阅事件流
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }
}
