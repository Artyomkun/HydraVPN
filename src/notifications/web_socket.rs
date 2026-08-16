use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{broadcast, Mutex};
use uuid::Uuid;

pub struct WebSocketNotifier {
    pub broadcast_tx: broadcast::Sender<String>,
    subscribers: Arc<Mutex<HashMap<Uuid, tokio::sync::mpsc::UnboundedSender<String>>>>,
}

impl WebSocketNotifier {
    pub fn new() -> Self {
        let (broadcast_tx, _) = broadcast::channel(1024);
        Self {
            broadcast_tx,
            subscribers: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn subscribe(&self) -> (broadcast::Receiver<String>, Uuid) {
        let rx: broadcast::Receiver<String> = self.broadcast_tx.subscribe();
        let id: Uuid = Uuid::new_v4();
        (rx, id)
    }

    pub fn broadcast(&self, message: &str) {
        let _ = self.broadcast_tx.send(message.to_string());
    }

    pub fn notify_proxy_update(&self, proxy_id: Uuid) {
        let message: String = serde_json::json!({
            "type": "proxy_update",
            "proxy_id": proxy_id.to_string(),
            "timestamp": chrono::Utc::now().to_rfc3339(),
        })
        .to_string();

        tracing::info!("📡 Broadcasting proxy update: {}", message);
        self.broadcast(&message);
    }

    pub fn notify_relocation(&self, node_id: Uuid, new_location: &str) {
        let message: String = serde_json::json!({
            "type": "relocation",
            "node_id": node_id.to_string(),
            "new_location": new_location,
            "timestamp": chrono::Utc::now().to_rfc3339(),
        })
        .to_string();

        tracing::info!("🔄 Broadcasting relocation: {}", message);
        self.broadcast(&message);
    }

    pub fn notify_status(&self, status: &str, message: &str) {
        let msg: String = serde_json::json!({
            "type": "status",
            "status": status,
            "message": message,
            "timestamp": chrono::Utc::now().to_rfc3339(),
        })
        .to_string();

        tracing::info!("📊 Broadcasting status: {}", msg);
        self.broadcast(&msg);
    }

    pub async fn handle_client_message(&self, text: &str) -> Result<(), String> {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|e: serde_json::Error| format!("Invalid JSON: {}", e))?;

        let msg_type: &str = value.get("type")
            .and_then(|t: &serde_json::Value| t.as_str())
            .unwrap_or("unknown");

        match msg_type {
            "ping" => {
                tracing::debug!("📡 Client ping received");
                let response: String = serde_json::json!({
                    "type": "pong",
                    "timestamp": chrono::Utc::now().to_rfc3339(),
                })
                .to_string();
                self.broadcast(&response);
                Ok(())
            }
            "status_request" => {
                tracing::debug!("📊 Client status request received");
                self.notify_status("ok", "HydraVPN is running");
                Ok(())
            }
            _ => {
                tracing::warn!("⚠️ Unknown client message type: {}", msg_type);
                Err(format!("Unknown message type: {}", msg_type))
            }
        }
    }
}

impl Default for WebSocketNotifier {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for WebSocketNotifier {
    fn clone(&self) -> Self {
        Self {
            broadcast_tx: self.broadcast_tx.clone(),
            subscribers: Arc::clone(&self.subscribers),
        }
    }
}