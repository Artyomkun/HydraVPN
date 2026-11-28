use axum::{
    Json, Router,
    extract::{
        Path, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use futures::{SinkExt, StreamExt};
use std::sync::Arc;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::api::handlers::{health_handler, metrics_handler};
use crate::api::mobile::{MobileState, mobile_routes};
use crate::node::pool::NodePool;
use crate::notifications::web_socket::WebSocketNotifier;
use crate::proxy::manager::ProxyManager;
use crate::proxy::manager::ProxyStats;
use crate::relocation::RelocationManager;
use crate::relocation::{Location, RelocationReason, RelocationStats};

pub async fn node_routes(pool: Arc<NodePool>) -> Router {
    Router::new().route("/nodes", get(get_all_nodes)).route("/nodes/:id", get(get_node).delete(delete_node)).route("/nodes/:id/regenerate", post(regenerate_node)).route("/nodes/generate", post(generate_nodes)).with_state(pool)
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

pub async fn create_routes(
    pool: Arc<NodePool>,
    relocation_manager: Arc<RelocationManager>,
    proxy_manager: Arc<ProxyManager>,
    mobile_state: Arc<MobileState>,
) -> Router {
    let notifier: Arc<WebSocketNotifier> = proxy_manager.get_notifier().await;

    Router::new().nest("/api", mobile_routes(pool.clone(), proxy_manager.clone(), mobile_state).await).merge(node_routes(pool).await).merge(relocation_routes(relocation_manager).await).merge(proxy_routes(proxy_manager).await).merge(system_routes().await).merge(ws_routes(notifier).await)
}

pub async fn delete_node(
    Path(id): Path<Uuid>,
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>
) -> axum::http::StatusCode {
    if pool.remove_node(id).await {
        axum::http::StatusCode::NO_CONTENT
    } else {
        axum::http::StatusCode::NOT_FOUND
    }
}

pub async fn regenerate_node(
    Path(id): Path<Uuid>,
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>
) -> Result<Json<crate::db::models::Node>, axum::http::StatusCode> {
    let node: Option<crate::db::Node> = pool.regenerate_node(id).await;
    match node {
        Some(node) => Ok(Json(node)),
        None => Err(axum::http::StatusCode::NOT_FOUND),
    }
}

pub async fn generate_nodes(
    axum::extract::State(pool): axum::extract::State<Arc<NodePool>>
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

pub async fn relocation_routes(manager: Arc<RelocationManager>) -> Router {
    Router::new().route("/relocate/:id", post(relocate_node)).route("/relocate/status", get(relocation_status)).with_state(manager)
}

pub async fn relocate_node(
    Path(id): Path<Uuid>,
    axum::extract::State(manager): axum::extract::State<Arc<RelocationManager>>
) -> Result<Json<Location>, StatusCode> {
    match manager.relocate_node(id, RelocationReason::Manual, None, None).await {
        Ok((location, _)) => Ok(Json(location)),
        Err(_) => Err(StatusCode::NOT_FOUND),
    }
}

pub async fn relocation_status(
    axum::extract::State(manager): axum::extract::State<Arc<RelocationManager>>
) -> Json<RelocationStats> {
    let stats: RelocationStats = manager.get_relocation_stats().await;
    Json(stats)
}

pub async fn proxy_routes(manager: Arc<ProxyManager>) -> Router {
    Router::new().route("/stats", get(get_stats)).route("/status", get(get_status)).with_state(manager)
}

pub async fn get_stats(
    axum::extract::State(manager): axum::extract::State<Arc<ProxyManager>>
) -> Json<ProxyStats> {
    let stats: ProxyStats = manager.get_stats().await;
    Json(stats)
}

pub async fn get_status(
    axum::extract::State(manager): axum::extract::State<Arc<ProxyManager>>
) -> Json<serde_json::Value> {
    let stats: ProxyStats = manager.get_stats().await;
    Json(serde_json::json!({
        "status": "running",
        "stats": stats,
        "timestamp": time::OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),
    }))
}

pub async fn system_routes() -> Router {
    Router::new().route("/health", get(health_handler)).route("/", get(root)).route("/metrics", get(metrics_handler))
}

pub async fn root() -> &'static str {
    "HydraVPN API v1.0"
}

pub async fn ws_routes(notifier: Arc<WebSocketNotifier>) -> Router {
    Router::new().route("/ws", get(ws_handler)).with_state(notifier)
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
    let (mut rx, _sub_id): (tokio::sync::broadcast::Receiver<String>, Uuid) = notifier.subscribe().await;
    let send_task: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
            let mut sender: tokio::sync::MutexGuard<
                '_,
                futures::prelude::stream::SplitSink<WebSocket, Message>,
            > = send_sender.lock().await;
            if sender.send(Message::Text(msg.into())).await.is_err() {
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
                    if sender.send(Message::Text(format!("Pong received: {:?}", data).into())).await.is_err() {
                        break;
                    }
                }
                Message::Close(frame) => {
                    if let Some(frame) = frame {
                        tracing::info!(
                            "🔌 Client closed connection: {} {}",
                            frame.code,
                            frame.reason
                        );
                    } else {
                        tracing::info!("🔌 Client closed connection");
                    }

                    let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message> > = recv_sender.lock().await;
                    let _ = sender.send(
                        Message::Close(
                            Some(
                                axum::extract::ws::CloseFrame {
                                    code: 1000,
                                    reason: "Normal closure".into(),
                                }
                            )
                        )
                    ).await;
                    break;
                }
                Message::Text(text) => {
                    if let Err(e) = notifier.handle_client_message(&text).await {
                        tracing::warn!("⚠️ Client message error: {}", e);
                        let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = recv_sender.lock().await;
                        if sender.send(Message::Text(format!("Error: {}", e).into())).await.is_err() {
                            break;
                        }
                    }
                }
                Message::Binary(data) => {
                    tracing::debug!("📦 Received binary message: {} bytes", data.len());
                    let mut sender: tokio::sync::MutexGuard<'_, futures::prelude::stream::SplitSink<WebSocket, Message>> = recv_sender.lock().await;
                    if sender.send(Message::Text(format!("Binary received: {} bytes", data.len()).into())).await.is_err() {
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
    let _ = sender.send(
        Message::Close(
            Some(
                axum::extract::ws::CloseFrame {
                    code: 1000,
                    reason: "HydraVPN shutting down".into(),
                }
            )
        )
    ).await;
}
