use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::broadcast;
use uuid::Uuid;

const BROADCAST_CHANNEL_CAPACITY: usize = 1024;

#[derive(Debug, Error)]
pub enum WsError {
    #[error("Invalid JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),

    #[error("Failed to format timestamp: {0}")]
    TimestampFormat(#[from] time::error::Format),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsClientMessage {
    Ping,
    StatusRequest,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsServerMessage {
    ProxyUpdate {
        proxy_id: Uuid,
        timestamp: String,
    },
    Relocation {
        node_id: Uuid,
        new_location: String,
        timestamp: String,
    },
    Status {
        status: String,
        message: String,
        timestamp: String,
    },
    Pong {
        timestamp: String,
    },
}

#[derive(Clone)]
pub struct WebSocketNotifier {
    pub broadcast_tx: broadcast::Sender<String>,
}

impl WebSocketNotifier {
    pub async fn new() -> Self {
        Self::default()
    }

    pub async fn subscribe(&self) -> (broadcast::Receiver<String>, Uuid) {
        (self.broadcast_tx.subscribe(), Uuid::new_v4())
    }

    pub async fn broadcast(&self, message: &str) {
        let _ = self.broadcast_tx.send(message.to_string());
    }

    pub async fn broadcast_event(&self, event: &WsServerMessage) {
        match serde_json::to_string(event) {
            Ok(json) => self.broadcast(&json).await,
            Err(e) => tracing::error!("Failed to serialize WS event: {}", e),
        }
    }

    pub async fn notify_proxy_update(&self, proxy_id: Uuid) {
        let event: WsServerMessage = WsServerMessage::ProxyUpdate {
            proxy_id,
            timestamp: Self::now_rfc3339(),
        };
        tracing::info!("📡 Broadcasting proxy update for {}", proxy_id);
        self.broadcast_event(&event).await;
    }

    pub async fn notify_relocation(&self, node_id: Uuid, new_location: &str) {
        let event: WsServerMessage = WsServerMessage::Relocation {
            node_id,
            new_location: new_location.to_string(),
            timestamp: Self::now_rfc3339(),
        };
        tracing::info!("🔄 Broadcasting relocation for {} -> {}", node_id, new_location);
        self.broadcast_event(&event).await;
    }

    pub async fn notify_status(&self, status: &str, message: &str) {
        let event: WsServerMessage = WsServerMessage::Status {
            status: status.to_string(),
            message: message.to_string(),
            timestamp: Self::now_rfc3339(),
        };
        tracing::info!("📊 Broadcasting status: {} ({})", status, message);
        self.broadcast_event(&event).await;
    }

    pub async fn handle_client_message(&self, text: &str) -> Result<String, WsError> {
        let msg: WsClientMessage = serde_json::from_str(text)?;

        let response: WsServerMessage = match msg {
            WsClientMessage::Ping => {
                tracing::debug!("📡 Client ping received");
                WsServerMessage::Pong {
                    timestamp: Self::now_rfc3339(),
                }
            }
            WsClientMessage::StatusRequest => {
                tracing::debug!("📊 Client status request received");
                WsServerMessage::Status {
                    status: "ok".to_string(),
                    message: "HydraVPN is running".to_string(),
                    timestamp: Self::now_rfc3339(),
                }
            }
        };

        Ok(serde_json::to_string(&response)?)
    }

    fn now_rfc3339() -> String {
        OffsetDateTime::now_utc().format(&Rfc3339).unwrap_or_else(|_| String::new())
    }
}

impl Default for WebSocketNotifier {
    fn default() -> Self {
        let (broadcast_tx, _) = broadcast::channel(BROADCAST_CHANNEL_CAPACITY);
        Self { broadcast_tx }
    }
}