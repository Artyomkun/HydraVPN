// ============================================================
//  API Routes - Определение маршрутов
// ============================================================

use std::sync::Arc;
use tokio::sync::Mutex;
use axum::{
    Router,
    routing::{get, post},
    extract::{
        Path,
        ws::{WebSocket, WebSocketUpgrade, Message},
        State,
    },
    response::IntoResponse,
    Json,
};
use futures_util::{SinkExt, StreamExt};
use uuid::Uuid;

use crate::api::handlers::metrics_handler;
use crate::node::pool::NodePool;
use crate::relocation::RelocationManager;
use crate::relocation::{RelocationReason, Location, RelocationStats};
use crate::proxy::manager::ProxyManager;
use crate::proxy::manager::ProxyStats;
use crate::notifications::web_socket::WebSocketNotifier;

pub fn node_routes(pool: Arc<NodePool>) -> Router {
    Router::new()
        .route("/nodes", get(get_all_nodes))
        .route("/nodes/:id", get(get_node).delete(delete_node))
        .route("/nodes/:id/regenerate", post(regenerate_node))
        .route("/nodes/generate", post(generate_nodes))
        .with_state(pool)
}

pub async fn get_all_nodes(
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>,
) -> Json<Vec<crate::db::models::Node>> {
    let nodes: Vec<crate::db::Node> = pool.get_all_nodes().await;
    Json(nodes)
}

pub async fn get_node(
    Path(id): Path<Uuid>,
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>,
) -> Json<Option<crate::db::models::Node>> {
    let node: Option<crate::db::Node> = pool.get_node(id).await;
    Json(node)
}

pub fn create_routes(
    pool: Arc<NodePool>,
    relocation_manager: Arc<RelocationManager>,
    proxy_manager: Arc<ProxyManager>,
) -> Router {
    let notifier: Arc<WebSocketNotifier> = proxy_manager.get_notifier();
    
    Router::new()
        .merge(node_routes(pool))
        .merge(relocation_routes(relocation_manager))
        .merge(proxy_routes(proxy_manager))
        .merge(system_routes())
        .merge(ws_routes(notifier))
}

pub async fn delete_node(
    Path(id): Path<Uuid>,
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>,
) -> axum::http::StatusCode {
    if pool.remove_node(id).await {
        axum::http::StatusCode::NO_CONTENT
    } else {
        axum::http::StatusCode::NOT_FOUND
    }
}

pub async fn regenerate_node(
    Path(id): Path<Uuid>,
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>,
) -> Json<crate::db::models::Node> {
    let node: crate::db::Node = pool.regenerate_node(id).await;
    Json(node)
}

pub async fn generate_nodes(
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>,
) -> Json<Vec<crate::db::models::Node>> {
    let generator: crate::node::NodeGenerator = crate::node::generator::NodeGenerator::new();
    let real: crate::db::Node = generator.generate_real_node(8443);
    let decoys: Vec<crate::db::Node> = generator.generate_decoy_nodes(5, 8444);

    let mut nodes: Vec<crate::db::Node> = vec![real];
    nodes.extend(decoys);

    for node in &nodes {
        pool.add_node(node.clone()).await;
    }

    Json(nodes)
}

pub fn relocation_routes(manager: Arc<RelocationManager>) -> Router {
    Router::new()
        .route("/relocate/:id", post(relocate_node))
        .route("/relocate/status", get(relocation_status))
        .with_state(manager)
}

pub async fn relocate_node(
    Path(id): Path<Uuid>,
    axum::extract::State(manager): axum::extract::State<Arc<RelocationManager>>,
) -> Json<Location> {
    let location: Location = manager.relocate_node(id, RelocationReason::Manual).await.unwrap();
    Json(location)
}

pub async fn relocation_status(
    axum::extract::State(manager): axum::extract::State<Arc<RelocationManager>>,
) -> Json<RelocationStats> {
    let stats: RelocationStats = manager.get_relocation_stats().await;
    Json(stats)
}

pub fn proxy_routes(manager: Arc<ProxyManager>) -> Router {
    Router::new()
        .route("/stats", get(get_stats))
        .route("/status", get(get_status))
        .with_state(manager)
}

pub async fn get_stats(
    axum::extract::State(manager): axum::extract::State<Arc<ProxyManager>>,
) -> Json<ProxyStats> {
    let stats: ProxyStats = manager.get_stats().await;
    Json(stats)
}

pub async fn get_status(
    axum::extract::State(manager): axum::extract::State<Arc<ProxyManager>>,
) -> Json<serde_json::Value> {
    let stats: ProxyStats = manager.get_stats().await;
    Json(serde_json::json!({
        "status": "running",
        "stats": stats,
        "timestamp": chrono::Utc::now().to_rfc3339(),
    }))
}

pub fn system_routes() -> Router {
    Router::new()
        .route("/health", get(health_check))
        .route("/", get(root))
        .route("/metrics", get(metrics_handler))
}

pub async fn health_check() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "HydraVPN",
        "version": "v1.0",
        "timestamp": chrono::Utc::now().to_rfc3339(),
    }))
}

pub async fn root() -> &'static str {
    "HydraVPN API v1.0"
}

pub fn ws_routes(notifier: Arc<WebSocketNotifier>) -> Router {
    Router::new()
        .route("/ws", get(ws_handler))
        .with_state(notifier)
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(notifier): State<Arc<WebSocketNotifier>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket: WebSocket| handle_ws_socket(socket, notifier))
}

async fn handle_ws_socket(socket: WebSocket, notifier: Arc<WebSocketNotifier>) {
    let (ws_sender, mut ws_receiver) = socket.split();
    let ws_sender: Arc<Mutex<futures::prelude::stream::SplitSink<WebSocket, Message>>> = Arc::new(Mutex::new(ws_sender));
    let send_sender: Arc<Mutex<futures::prelude::stream::SplitSink<WebSocket, Message>>> = ws_sender.clone();
    let mut rx: tokio::sync::broadcast::Receiver<String> = notifier.broadcast_tx.subscribe();

    let send_task: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
            let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = send_sender.lock().await;
            if sender.send(Message::Text(msg)).await.is_err() {
                break;
            }
        }
    });

    let recv_sender: Arc<Mutex<futures::prelude::stream::SplitSink<WebSocket, Message>>> = ws_sender.clone();
    let recv_task: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        while let Some(Ok(msg)) = ws_receiver.next().await {
            match msg {
                Message::Ping(data) => {
                    let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = recv_sender.lock().await;
                    if sender.send(Message::Pong(data)).await.is_err() {
                        break;
                    }
                }
                Message::Pong(data) => {
                    let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = recv_sender.lock().await;
                    if sender.send(Message::Text(format!("Pong received: {:?}", data))).await.is_err() {
                        break;
                    }
                }
                Message::Close(frame) => {
                    if let Some(frame) = frame {
                        tracing::info!("🔌 Client closed connection: {} {}", frame.code, frame.reason);
                    } else {
                        tracing::info!("🔌 Client closed connection");
                    }

                    let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = recv_sender.lock().await;
                    let _ = sender.send(Message::Close(Some(
                        axum::extract::ws::CloseFrame {
                            code: 1000,
                            reason: "Normal closure".into(),
                        }
                    ))).await;
                    break;
                }
                Message::Text(text) => {
                    if let Err(e) = notifier.handle_client_message(&text).await {
                        tracing::warn!("⚠️ Client message error: {}", e);
                        let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = recv_sender.lock().await;
                        if sender.send(Message::Text(format!("Error: {}", e))).await.is_err() {
                            break;
                        }
                    }
                }
                Message::Binary(data) => {
                    tracing::debug!("📦 Received binary message: {} bytes", data.len());
                    let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = recv_sender.lock().await;
                    if sender.send(Message::Text(format!("Binary received: {} bytes", data.len()))).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    tokio::select! {
        _ = send_task => {},
        _ = recv_task => {},
    }

    let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = ws_sender.lock().await;
    let _ = sender.send(Message::Close(Some(
        axum::extract::ws::CloseFrame {
            code: 1000,
            reason: "HydraVPN shutting down".into(),
        }
    ))).await;
}