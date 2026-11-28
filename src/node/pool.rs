use crate::db::models::Node;
use crate::node::generator::{NodeGenerator, NODE_TYPE_DECOY, NODE_TYPE_REAL};
use crate::node::watcher::NodeWatcher;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;
use uuid::Uuid;

const DEFAULT_STATE_DIR: &str = "/var/lib/hydra";

#[derive(Clone)]
pub struct NodePool {
    nodes: Arc<RwLock<HashMap<Uuid, Node>>>,
    generator: Arc<NodeGenerator>,
    watcher: Arc<NodeWatcher>,
    state_dir: PathBuf,
    watcher_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodePoolStats {
    pub total_nodes: usize,
    pub real_nodes: usize,
    pub decoy_nodes: usize,
    pub dead_nodes: usize,
    pub avg_latency_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StateSnapshot {
    pub timestamp: time::OffsetDateTime,
    pub nodes: Vec<Node>,
    pub stats: NodePoolStats,
    pub version: String,
}

impl NodePool {
    pub async fn new() -> Self {
        Self::with_state_dir(PathBuf::from(DEFAULT_STATE_DIR)).await
    }

    pub async fn with_state_dir(state_dir: PathBuf) -> Self {
        let generator: Arc<NodeGenerator> = Arc::new(NodeGenerator::new());
        let watcher: Arc<NodeWatcher> = Arc::new(NodeWatcher::new(generator.clone()));

        let pool: NodePool = Self {
            nodes: Arc::new(RwLock::new(HashMap::new())),
            generator,
            watcher,
            state_dir,
            watcher_handle: Arc::new(Mutex::new(None)),
        };

        pool.initialize_pool().await;

        let nodes: Arc<RwLock<HashMap<Uuid, Node>>> = pool.nodes.clone();
        let watcher: Arc<NodeWatcher> = pool.watcher.clone();
        let handle: JoinHandle<()> = tokio::spawn(async move {
            watcher.start_watching(nodes).await;
        });
        *pool.watcher_handle.lock().await = Some(handle);

        pool
    }

    pub async fn shutdown(&self) {
        if let Some(handle) = self.watcher_handle.lock().await.take() {
            handle.abort();
        }
    }

    async fn initialize_pool(&self) {
        let initial_nodes: Vec<Node> = self.generator.generate_initial_set(2);
        let mut nodes: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, Node>> = self.nodes.write().await;
        for node in initial_nodes {
            nodes.insert(node.id, node);
        }
        tracing::info!("✅ Initialized pool with {} nodes", nodes.len());
    }

    pub async fn add_node(&self, node: Node) {
        self.nodes.write().await.insert(node.id, node);
    }

    pub async fn get_all_nodes(&self) -> Vec<Node> {
        self.nodes.read().await.values().cloned().collect()
    }

    pub async fn get_node(&self, id: Uuid) -> Option<Node> {
        self.nodes.read().await.get(&id).cloned()
    }

    pub async fn remove_node(&self, id: Uuid) -> bool {
        let removed: Option<Node> = self.nodes.write().await.remove(&id);
        if let Some(node) = removed {
            self.generator.release_port(node.port);
            true
        } else {
            false
        }
    }

    pub async fn regenerate_node(&self, id: Uuid) -> Option<Node> {
        let mut nodes: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, Node>> = self.nodes.write().await;
        let old_node: Node = nodes.remove(&id)?;
        let new_node: Node = self.generator.regenerate_dead_node(&old_node);
        nodes.insert(new_node.id, new_node.clone());

        tracing::info!(
            "🔄 Regenerated node: {} -> {}:{}",
            id,
            new_node.address,
            new_node.port
        );
        Some(new_node)
    }

    pub async fn rebalance(&self) -> Result<(), String> {
        let mut nodes: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, Node>> = self.nodes.write().await;
        let real_count: usize = nodes.values().filter(|n: &&Node| n.node_type == NODE_TYPE_REAL).count();
        let decoy_count: usize = nodes.values().filter(|n: &&Node| n.node_type == NODE_TYPE_DECOY).count();
        let target_decoys: usize = real_count * self.generator.decoy_multiplier() as usize;

        if decoy_count < target_decoys {
            let needed: usize = target_decoys - decoy_count;
            tracing::info!("🔄 Rebalancing: adding {} decoy nodes", needed);

            for _ in 0..needed {
                let decoy: Node = self.generator.generate_decoy_nodes(1, 8444).into_iter().next().unwrap();
                nodes.insert(decoy.id, decoy);
            }
        } else if decoy_count > target_decoys {
            let excess: usize = decoy_count - target_decoys;
            tracing::info!("🔄 Rebalancing: removing {} excess decoy nodes", excess);

            let decoy_ids: Vec<Uuid> = nodes.values().filter(|n: &&Node| n.node_type == NODE_TYPE_DECOY).map(|n: &Node| n.id).take(excess).collect();

            for id in decoy_ids {
                if let Some(removed) = nodes.remove(&id) {
                    self.generator.release_port(removed.port);
                }
            }
        }

        Ok(())
    }

    pub async fn get_stats(&self) -> NodePoolStats {
        let nodes: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, Node>> = self.nodes.read().await;
        Self::compute_stats(&nodes, self.watcher.kill_threshold())
    }

    fn compute_stats(nodes: &HashMap<Uuid, Node>, kill_threshold: u32) -> NodePoolStats {
        let real_nodes: usize = nodes.values().filter(|n: &&Node| n.node_type == NODE_TYPE_REAL).count();
        let decoy_nodes: usize = nodes.values().filter(|n: &&Node| n.node_type == NODE_TYPE_DECOY).count();
        let dead_nodes: usize = nodes.values().filter(|n: &&Node| n.kill_count >= kill_threshold).count();

        NodePoolStats {
            total_nodes: nodes.len(),
            real_nodes,
            decoy_nodes,
            dead_nodes,
            avg_latency_ms: 0,
        }
    }

    pub async fn save_state(&self) -> Result<(), String> {
        let (nodes_vec, stats) = {
            let guard: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, Node>> = self.nodes.read().await;
            let stats: NodePoolStats = Self::compute_stats(&guard, self.watcher.kill_threshold());
            let nodes_vec: Vec<Node> = guard.values().cloned().collect();
            (nodes_vec, stats)
        };

        tracing::info!("💾 Saving pool state: {} nodes", nodes_vec.len());

        let state: StateSnapshot = StateSnapshot {
            timestamp: time::OffsetDateTime::now_utc(),
            nodes: nodes_vec,
            stats: stats.clone(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        };

        if !tokio::fs::try_exists(&self.state_dir).await.unwrap_or(false) {
            tokio::fs::create_dir_all(&self.state_dir).await.map_err(|e: std::io::Error| format!("Failed to create state directory: {e}"))?;
        }

        let state_json: String = serde_json::to_string_pretty(&state).map_err(|e: serde_json::Error| format!("Failed to serialize state: {e}"))?;
        let state_path: PathBuf = self.state_dir.join("state.json");
        Self::write_atomic(&state_path, &self.state_dir.join("state.tmp"), state_json).await?;

        let stats_json: String = serde_json::to_string_pretty(&stats).map_err(|e: serde_json::Error| format!("Failed to serialize stats: {e}"))?;
        let stats_path: PathBuf = self.state_dir.join("stats.json");
        Self::write_atomic(&stats_path, &self.state_dir.join("stats.tmp"), stats_json).await?;

        tracing::info!("✅ Pool state saved to {}", state_path.display());
        Ok(())
    }

    async fn write_atomic(
        target_path: &PathBuf,
        temp_path: &PathBuf,
        content: String,
    ) -> Result<(), String> {
        tokio::fs::write(temp_path, content).await.map_err(|e: std::io::Error| format!("Failed to write {}: {e}", temp_path.display()))?;
        tokio::fs::rename(temp_path, target_path).await.map_err(|e: std::io::Error| format!("Failed to rename to {}: {e}", target_path.display()))?;
        Ok(())
    }
}