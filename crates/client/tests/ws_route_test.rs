use std::net::SocketAddr;

use client::pin_download::PinDownloadState;
use client::ws::{Broadcaster, WsEvent};
use client::{AppState, api};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};
use tempfile::TempDir;

struct WsRouteEnv {
    pub addr: SocketAddr,
    pub broadcaster: Broadcaster,
    pub _dir: TempDir,
    pub _server_task: JoinHandle<()>,
}

async fn setup_ws_server() -> WsRouteEnv {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let pool = client::db::create_pool(db_path.to_str().unwrap())
        .await
        .unwrap();
    client::db::migrate(&pool).await.unwrap();

    let cache = client::cache::BlobCache::new(dir.path().join("cache"));
    cache.ensure_dirs().await.unwrap();

    let broadcaster = Broadcaster::new();
    let state = AppState {
        db: pool,
        cache,
        tree: client::tree::NodeTree::new(),
        server_url: None,
        pin_state: PinDownloadState::new(),
        broadcaster: broadcaster.clone(),
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = api::router(state);
    let server_task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    WsRouteEnv {
        addr,
        broadcaster,
        _dir: dir,
        _server_task: server_task,
    }
}

async fn recv_message(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
) -> Message {
    timeout(Duration::from_secs(1), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn test_ws_route_forwards_broadcast_events_in_order() {
    let env = setup_ws_server().await;
    let url = format!("ws://{}/api/ws", env.addr);
    let (mut ws, _) = connect_async(url).await.unwrap();
    tokio::task::yield_now().await;

    env.broadcaster.send(WsEvent::NodesChanged {
        node_ids: vec!["n1".to_string()],
    });
    env.broadcaster.send(WsEvent::SyncCompleted);

    let first = recv_message(&mut ws).await;
    let second = recv_message(&mut ws).await;

    let first_json: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
    let second_json: Value = serde_json::from_str(second.to_text().unwrap()).unwrap();
    assert_eq!(first_json["type"], "NodesChanged");
    assert_eq!(first_json["data"]["node_ids"][0], "n1");
    assert_eq!(second_json["type"], "SyncCompleted");

    ws.close(None).await.unwrap();
}

#[tokio::test]
async fn test_ws_route_replies_to_ping_with_pong() {
    let env = setup_ws_server().await;
    let url = format!("ws://{}/api/ws", env.addr);
    let (mut ws, _) = connect_async(url).await.unwrap();

    ws.send(Message::Ping(b"hello".to_vec().into())).await.unwrap();
    let msg = recv_message(&mut ws).await;
    match msg {
        Message::Pong(payload) => assert_eq!(payload.to_vec(), b"hello"),
        other => panic!("expected pong, got {other:?}"),
    }

    ws.close(None).await.unwrap();
}