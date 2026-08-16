use std::sync::Arc;
use tokio::time::{self, Duration};
use crate::db::models::{Node, KillEvent};
use crate::node::generator::NodeGenerator;

pub struct NodeWatcher {
    generator: Arc<NodeGenerator>,
    check_interval: Duration,
    kill_threshold: u32,
}

impl NodeWatcher {
    pub fn new(generator: Arc<NodeGenerator>) -> Self {
        Self {
            generator,
            check_interval: Duration::from_secs(30),
            kill_threshold: 3,
        }
    }

    pub async fn start_watching(&self, nodes: Vec<Node>) {
        let mut interval: time::Interval = time::interval(self.check_interval);
        
        loop {
            interval.tick().await;
            self.check_nodes(&nodes).await;
        }
    }

    async fn check_nodes(&self, nodes: &[Node]) {
        for node in nodes {
            if node.status == "active" {
                match self.check_node_health(node).await {
                    Ok(is_alive) => {
                        if !is_alive {
                            self.handle_dead_node(node).await;
                        }
                    }
                    Err(e) => {
                        tracing::error!("Error checking node {}: {}", node.id, e);
                    }
                }
            }
        }
    }

    async fn check_node_health(&self, node: &Node) -> Result<bool, anyhow::Error> {
        let timeout: Duration = Duration::from_secs(5);
        let addr: String = format!("{}:{}", node.address, node.port);
        
        let result: Result<Result<tokio::net::TcpStream, std::io::Error>, time::error::Elapsed> = tokio::time::timeout(timeout, tokio::net::TcpStream::connect(&addr)).await;
        
        match result {
            Ok(Ok(_)) => Ok(true),
            _ => Ok(false),
        }
    }

    async fn handle_dead_node(&self, node: &Node) {
        tracing::warn!("⚠️ Node {} is dead, regenerating...", node.id);
        let new_node: Node = self.generator.regenerate_dead_node(node);
        let kill_event: KillEvent = KillEvent {
            node_id: node.id,
            reason: "Connection refused / timeout".to_string(),
            timestamp: chrono::Utc::now(),
        };
        self.update_node_in_db(node, &new_node).await;
        self.log_kill_event(kill_event).await;
        self.notify_clients(&new_node).await;
        tracing::info!("✅ New node generated: {}:{}", new_node.address, new_node.port);
    }

    async fn update_node_in_db(&self, old_node: &Node, new_node: &Node) {
        println!("🔄 Updating node {} -> {}:{}", old_node.id, new_node.address, new_node.port);
    }

    async fn log_kill_event(&self, event: KillEvent) {
        println!("💀 Kill event: {}", event.reason);
    }

    async fn notify_clients(&self, node: &Node) {
        let config: crate::db::NodeConfig = node.to_client_config();
        let json: String = serde_json::to_string(&config).unwrap();
        println!("📡 New config for clients: {}", json);
    }
}