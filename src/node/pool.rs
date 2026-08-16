use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::path::PathBuf;
use uuid::Uuid;
use serde::Serialize;
use crate::db::models::Node;
use crate::node::generator::NodeGenerator;
use crate::node::watcher::NodeWatcher;

#[derive(Clone)]
pub struct NodePool {
    nodes: Arc<Mutex<HashMap<Uuid, Node>>>,
    generator: Arc<NodeGenerator>,
    watcher: Arc<NodeWatcher>,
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
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub nodes: Vec<Node>,
    pub stats: NodePoolStats,
    pub version: String,
}

impl NodePool {
    pub async fn new() -> Self {
        let generator: Arc<NodeGenerator> = Arc::new(NodeGenerator::new());
        let watcher: Arc<NodeWatcher> = Arc::new(NodeWatcher::new(generator.clone()));
        
        let pool: NodePool = Self {
            nodes: Arc::new(Mutex::new(HashMap::new())),
            generator,
            watcher,
        };
        
        pool.initialize_pool().await;
        
        let pool_clone: NodePool = pool.clone();
        tokio::spawn(async move {
            pool_clone.start_watcher().await;
        });
        
        pool
    }

    async fn initialize_pool(&self) {
        let mut nodes: std::sync::MutexGuard<'_, HashMap<Uuid, Node>> = self.nodes.lock().unwrap();
        let real: Node = self.generator.generate_real_node(8443);
        nodes.insert(real.id, real);
        let decoys: Vec<Node> = self.generator.generate_decoy_nodes(5, 8444);
        for decoy in decoys {
            nodes.insert(decoy.id, decoy);
        }
        
        println!("✅ Initialized pool with {} nodes", nodes.len());
    }

    pub async fn add_node(&self, node: Node) {
        let mut nodes: std::sync::MutexGuard<'_, HashMap<Uuid, Node>> = self.nodes.lock().unwrap();
        nodes.insert(node.id, node);
    }

    pub async fn get_all_nodes(&self) -> Vec<Node> {
        let nodes: std::sync::MutexGuard<'_, HashMap<Uuid, Node>> = self.nodes.lock().unwrap();
        nodes.values().cloned().collect()
    }

    pub async fn get_node(&self, id: Uuid) -> Option<Node> {
        let nodes: std::sync::MutexGuard<'_, HashMap<Uuid, Node>> = self.nodes.lock().unwrap();
        nodes.get(&id).cloned()
    }

    pub async fn remove_node(&self, id: Uuid) -> bool {
        let mut nodes: std::sync::MutexGuard<'_, HashMap<Uuid, Node>> = self.nodes.lock().unwrap();
        nodes.remove(&id).is_some()
    }

    pub async fn regenerate_node(&self, id: Uuid) -> Node {
        let mut nodes: std::sync::MutexGuard<'_, HashMap<Uuid, Node>> = self.nodes.lock().unwrap();
        
        if let Some(old_node) = nodes.remove(&id) {
            let new_node: Node = self.generator.regenerate_dead_node(&old_node);
            nodes.insert(new_node.id, new_node.clone());
            
            println!("🔄 Regenerated node: {} -> {}:{}", id, new_node.address, new_node.port);
            new_node
        } else {
            let new_node: Node = self.generator.generate_decoy_nodes(1, 9000)[0].clone();
            nodes.insert(new_node.id, new_node.clone());
            new_node
        }
    }

    async fn start_watcher(&self) {
        let nodes: Vec<Node> = self.get_all_nodes().await;
        self.watcher.start_watching(nodes).await;
    }
    
    pub async fn rebalance(&self) -> Result<(), String> {
        let nodes: Vec<Node> = self.get_all_nodes().await;
        let real_count: usize = nodes.iter().filter(|n: &&Node| n.node_type == "real").count();
        let decoy_count: usize = nodes.iter().filter(|n: &&Node| n.node_type == "decoy").count();
        let target_decoys: usize = real_count * 5;
        
        if decoy_count < target_decoys {
            let needed: usize = target_decoys - decoy_count;
            tracing::info!("🔄 Rebalancing: adding {} decoy nodes", needed);
            
            for _ in 0..needed {
                let decoy: Node = self.generator.generate_decoy_nodes(1, 8444)[0].clone();
                self.add_node(decoy).await;
            }
        } else if decoy_count > target_decoys {
            let excess: usize = decoy_count - target_decoys;
            tracing::info!("🔄 Rebalancing: removing {} excess decoy nodes", excess);
            
            let decoy_ids: Vec<Uuid> = nodes.iter()
                .filter(|n: &&Node| n.node_type == "decoy")
                .map(|n: &Node| n.id)
                .collect();
            
            for id in decoy_ids.iter().take(excess) {
                self.remove_node(*id).await;
            }
        }
        
        Ok(())
    }
    
    /// Получение статистики пула
    pub async fn get_stats(&self) -> NodePoolStats {
        let nodes: Vec<Node> = self.get_all_nodes().await;
        let real_nodes: usize = nodes.iter().filter(|n: &&Node| n.node_type == "real").count();
        let decoy_nodes: usize = nodes.iter().filter(|n: &&Node| n.node_type == "decoy").count();
        let dead_nodes: usize = nodes.iter().filter(|n: &&Node| n.kill_count > 2).count();

        NodePoolStats {
            total_nodes: nodes.len(),
            real_nodes,
            decoy_nodes,
            dead_nodes,
            avg_latency_ms: 0,
        }
    }

    pub async fn save_state(&self) -> Result<(), String> {
        let nodes: Vec<Node> = self.get_all_nodes().await;
        tracing::info!("💾 Saving pool state: {} nodes", nodes.len());
        let state: StateSnapshot = StateSnapshot {
            timestamp: chrono::Utc::now(),
            nodes: nodes.clone(),
            stats: self.get_stats().await,
            version: env!("CARGO_PKG_VERSION").to_string(),
        };
        
        let json: String = serde_json::to_string_pretty(&state)
            .map_err(|e: serde_json::Error| format!("Failed to serialize state: {}", e))?;
        
        let state_dir: PathBuf = PathBuf::from("/var/lib/hydra");
        if !state_dir.exists() {
            std::fs::create_dir_all(&state_dir)
                .map_err(|e: std::io::Error| format!("Failed to create state directory: {}", e))?;
        }
        
        let state_path: PathBuf = state_dir.join("state.json");
        let temp_path: PathBuf = state_dir.join("state.tmp");
        std::fs::write(&temp_path, json)
            .map_err(|e: std::io::Error| format!("Failed to write state: {}", e))?;
        
        std::fs::rename(&temp_path, &state_path)
            .map_err(|e: std::io::Error| format!("Failed to rename state file: {}", e))?;
        
        tracing::info!("✅ Pool state saved to {}", state_path.display());
        
        let stats_path: PathBuf = state_dir.join("stats.json");
        let stats_json: String = serde_json::to_string_pretty(&state.stats)
            .map_err(|e: serde_json::Error| format!("Failed to serialize stats: {}", e))?;
        
        std::fs::write(&stats_path, stats_json)
            .map_err(|e: std::io::Error| format!("Failed to write stats: {}", e))?;
        
        Ok(())
    }
}
