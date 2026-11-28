use crate::db::models::{KillEvent, Node, NodeConfig};
use crate::node::generator::{NodeGenerator, NODE_STATUS_ACTIVE};
use ::time::OffsetDateTime;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::sync::Arc;
use tokio::sync::RwLock;
use tokio::task::JoinSet;
use tokio::time::{self, Duration, MissedTickBehavior};
use uuid::Uuid;

const HEALTH_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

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

    pub fn kill_threshold(&self) -> u32 {
        self.kill_threshold
    }

    pub async fn start_watching(&self, nodes: Arc<RwLock<HashMap<Uuid, Node>>>) {
        let mut interval: time::Interval = time::interval(self.check_interval);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            interval.tick().await;
            self.check_nodes(&nodes).await;
        }
    }

    pub async fn check_nodes(&self, nodes: &RwLock<HashMap<Uuid, Node>>) {
        let targets: Vec<(Uuid, String)> = {
            let guard: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, Node>> = nodes.read().await;
            guard.values().filter(|n: &&Node| n.status == NODE_STATUS_ACTIVE).map(|n: &Node| (n.id, format!("{}:{}", n.address, n.port))).collect()
        };

        let mut join_set: JoinSet<(Uuid, Result<bool, anyhow::Error>)> = JoinSet::new();
        for (id, addr) in targets {
            join_set.spawn(async move {
                let res: Result<bool, anyhow::Error> = Self::check_addr_health(&addr).await;
                (id, res)
            });
        }

        let mut dead_nodes = Vec::new();
        {
            let mut guard: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, Node>> = nodes.write().await;
            while let Some(join_res) = join_set.join_next().await {
                let (id, health_res) = match join_res {
                    Ok(pair) => pair,
                    Err(e) => {
                        tracing::error!("Health check task panicked or was cancelled: {}", e);
                        continue;
                    }
                };

                let Some(node) = guard.get_mut(&id) else {
                    continue;
                };
                node.last_check = OffsetDateTime::now_utc();

                match health_res {
                    Ok(true) => {
                        node.kill_count = 0;
                    }
                    Ok(false) => {
                        node.kill_count = node.kill_count.saturating_add(1);
                        if node.kill_count >= self.kill_threshold {
                            if let Some(dead) = guard.remove(&id) {
                                dead_nodes.push(dead);
                            }
                        } else {
                            tracing::warn!(
                                "Node {} failed health check ({}/{})",
                                node.id,
                                node.kill_count,
                                self.kill_threshold
                            );
                        }
                    }
                    Err(e) => {
                        tracing::error!("Error checking node {}: {}", node.id, e);
                    }
                }
            }
        }

        for dead in dead_nodes {
            let new_node: Node = self.handle_dead_node(&dead, "Connection refused / timeout").await;
            nodes.write().await.insert(new_node.id, new_node);
        }
    }

    async fn check_addr_health(addr: &str) -> Result<bool, anyhow::Error> {
        match tokio::time::timeout(HEALTH_CHECK_TIMEOUT, tokio::net::TcpStream::connect(addr)).await
        {
            Ok(Ok(_)) => Ok(true),
            Ok(Err(e)) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::TimedOut) => {Ok(false)},
            Ok(Err(e)) => Err(e.into()),
            Err(_) => Ok(false),
        }
    }

    async fn handle_dead_node(&self, node: &Node, reason: &str) -> Node {
        tracing::warn!("⚠️ Node {} is dead ({}), regenerating...", node.id, reason);
        let new_node: Node = self.generator.regenerate_dead_node(node);
        let kill_event: KillEvent = KillEvent {
            node_id: node.id,
            reason: reason.to_string(),
            timestamp: OffsetDateTime::now_utc(),
        };

        self.update_node_in_db(node, &new_node).await;
        self.log_kill_event(kill_event).await;
        self.notify_clients(&new_node).await;

        tracing::info!(
            "✅ New node generated: {}:{}",
            new_node.address,
            new_node.port
        );
        new_node
    }

    async fn update_node_in_db(&self, old_node: &Node, new_node: &Node) {
        tracing::info!(
            "🔄 Updating node {} -> {}:{}",
            old_node.id,
            new_node.address,
            new_node.port
        );
    }

    async fn log_kill_event(&self, event: KillEvent) {
        tracing::info!("💀 Kill event for {}: {}", event.node_id, event.reason);
    }

    async fn notify_clients(&self, node: &Node) {
        let config: NodeConfig = node.to_client_config();
        match serde_json::to_string(&config) {
            Ok(json) => tracing::info!("📡 New config for clients: {}", json),
            Err(e) => tracing::error!("Failed to serialize client config for {}: {}", node.id, e),
        }
    }
}