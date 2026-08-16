use std::collections::HashMap;
use std::sync::Arc;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use rand::prelude::SliceRandom;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;
use anyhow::{Result, anyhow};
use rand::{SeedableRng, Rng};
use rand::rngs::StdRng;
use metrics::{counter, gauge, histogram};

use crate::db::models::Node;
use crate::node::generator::NodeGenerator;

pub struct RelocationManager {
    nodes: Arc<RwLock<HashMap<Uuid, RelocatableNode>>>,
    history: Arc<Mutex<Vec<RelocationEvent>>>,
    generator: Arc<NodeGenerator>,
    config: RelocationConfig,
    metrics: Arc<RelocationMetrics>,
}

#[derive(Clone)]
pub struct RelocatableNode {
    pub id: Uuid,
    pub node: Node,
    pub status: RelocationStatus,
    pub location: Location,
    pub previous_locations: Vec<Location>,
    pub created_at: Instant,
    pub last_activity: Instant,
    pub kill_count: u32,
    pub relocation_count: u32,
    pub kill_threshold: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RelocationStatus {
    Active,
    Relocating,
    Relocated,
    Dead,
    Pending,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Location {
    pub address: String,
    pub port: u16,
    pub ws_path: Option<String>,
    pub uuid: String,
    pub flow: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RelocationEvent {
    pub node_id: Uuid,
    pub old_location: Location,
    pub new_location: Location,
    pub reason: RelocationReason,
    pub timestamp: Instant,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub enum RelocationReason {
    KillDetected,
    Performance,
    Manual,
    Rotation,
    Overload,
}

#[derive(Clone)]
pub struct RelocationConfig {
    pub max_relocations_per_minute: u32,
    pub min_lifetime_seconds: u64,
    pub kill_threshold: u32,
    pub relocation_cooldown: Duration,
    pub max_attempts: u32,
    pub port_range_start: u16,
    pub port_range_end: u16,
    pub ws_paths: Vec<String>,
}

pub struct RelocationMetrics {
    pub total_relocations: Arc<Mutex<u64>>,
    pub successful_relocations: Arc<Mutex<u64>>,
    pub failed_relocations: Arc<Mutex<u64>>,
    pub avg_relocation_time: Arc<Mutex<Vec<u64>>>,
}

impl RelocationManager {
    pub async fn new(config: RelocationConfig) -> Self {
        Self {
            nodes: Arc::new(RwLock::new(HashMap::new())),
            history: Arc::new(Mutex::new(Vec::with_capacity(1000))),
            generator: Arc::new(NodeGenerator::new()),
            config,
            metrics: Arc::new(RelocationMetrics::new()),
        }
    }

    pub async fn add_node(&self, node: Node) -> Result<Uuid> {
        let mut nodes: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, RelocatableNode>> = self.nodes.write().await;

        let location: Location = Location {
            address: node.address.clone(),
            port: node.port,
            ws_path: node.ws_path.clone(),
            uuid: node.uuid.clone(),
            flow: node.flow.clone(),
        };

        let relocatable: RelocatableNode = RelocatableNode {
            id: node.id,
            node: node.clone(),
            status: RelocationStatus::Active,
            location,
            previous_locations: Vec::new(),
            created_at: Instant::now(),
            last_activity: Instant::now(),
            kill_count: 0,
            relocation_count: 0,
            kill_threshold: self.config.kill_threshold,
        };

        nodes.insert(node.id, relocatable);
        tracing::info!("📍 Node {} added to relocation system", node.id);

        Ok(node.id)
    }

    pub async fn relocate_node(&self, id: Uuid, reason: RelocationReason) -> Result<Location> {
        let mut nodes: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, RelocatableNode>> = self.nodes.write().await;

        let node: &mut RelocatableNode = nodes.get_mut(&id)
            .ok_or_else(|| anyhow!("Node {} not found", id))?;

        if !self.can_relocate(node).await {
            return Err(anyhow!("Node {} cannot be relocated now", id));
        }

        tracing::info!("🚚 Relocating node {}...", id);
        let start: Instant = Instant::now();

        let old_location: Location = node.location.clone();
        node.previous_locations.push(old_location.clone());

        let new_location: Location = self.generate_new_location().await?;

        let old_status: RelocationStatus = node.status.clone();
        node.status = RelocationStatus::Relocating;
        node.location = new_location.clone();
        node.relocation_count += 1;

        match old_status {
            RelocationStatus::Active => {
                tracing::info!(
                    "🔄 Node {} actively relocating from {}:{} to {}:{}",
                    id,
                    old_location.address,
                    old_location.port,
                    new_location.address,
                    new_location.port
                );
                *self.metrics.successful_relocations.lock().await += 1;
            }
            RelocationStatus::Relocated => {
                tracing::info!(
                    "🔁 Node {} relocating AGAIN (relocation #{}) from {}:{} to {}:{}",
                    id,
                    node.relocation_count,
                    old_location.address,
                    old_location.port,
                    new_location.address,
                    new_location.port
                );
                if node.relocation_count > 5 {
                    tracing::warn!(
                        "⚠️ Node {} has relocated {} times — possible instability!",
                        id,
                        node.relocation_count
                    );
                    self.notify_alert(&format!("Node {} unstable: {} relocations", id, node.relocation_count)).await;
                    node.kill_threshold = node.kill_threshold.saturating_add(1);
                }
            }
            RelocationStatus::Dead => {
                tracing::info!("💀 Node {} resurrected to {}:{}", id, new_location.address, new_location.port);
                *self.metrics.successful_relocations.lock().await += 1;
            }
            RelocationStatus::Pending => {
                tracing::info!("⏳ Pending node {} now relocating to {}:{}", id, new_location.address, new_location.port);
                *self.metrics.successful_relocations.lock().await += 1;
            }
            _ => {
                tracing::debug!("📦 Node {} relocating from {:?} to {}:{}", id, old_status, new_location.address, new_location.port);
            }
        }

        node.node.address = new_location.address.clone();
        node.node.port = new_location.port;
        node.node.uuid = new_location.uuid.clone();
        node.node.ws_path = new_location.ws_path.clone();
        node.node.flow = new_location.flow.clone();

        let elapsed: u64 = start.elapsed().as_millis() as u64;
        *self.metrics.total_relocations.lock().await += 1;
        self.metrics.avg_relocation_time.lock().await.push(elapsed);

        let event: RelocationEvent = RelocationEvent {
            node_id: id,
            old_location,
            new_location: new_location.clone(),
            reason,
            timestamp: Instant::now(),
            duration_ms: elapsed,
        };
        self.history.lock().await.push(event);

        node.status = RelocationStatus::Relocated;

        tracing::info!("✅ Node {} relocated to {}:{} in {}ms", id, new_location.address, new_location.port, elapsed);

        self.notify_clients(id, &new_location).await?;

        Ok(new_location)
    }

    async fn notify_alert(&self, message: &str) {
        tracing::error!("🚨 ALERT: {}", message);
        counter!("alerts_total").increment(1);
    }

    async fn can_relocate(&self, node: &RelocatableNode) -> bool {
        if node.status == RelocationStatus::Relocating {
            return false;
        }

        let lifetime: u64 = node.created_at.elapsed().as_secs();
        if lifetime < self.config.min_lifetime_seconds {
            return false;
        }

        let relocations_last_minute: usize = self.history.lock().await
            .iter()
            .filter(|e: &&RelocationEvent| e.timestamp.elapsed() < Duration::from_secs(60))
            .count();
        if relocations_last_minute >= self.config.max_relocations_per_minute as usize {
            return false;
        }

        true
    }

    async fn generate_new_location(&self) -> Result<Location> {
        let mut rng: StdRng = StdRng::from_entropy();

        let port: u16 = rng.gen_range(self.config.port_range_start..self.config.port_range_end);
        let ws_path: Option<String> = self.config.ws_paths.choose(&mut rng).cloned();
        let uuid: String = Uuid::new_v4().to_string();
        let address: String = self.generate_address().await?;

        Ok(Location {
            address,
            port,
            ws_path,
            uuid,
            flow: Some("xtls-rprx-vision".to_string()),
        })
    }

    async fn generate_address(&self) -> Result<String> {
        let mut rng: StdRng = StdRng::from_entropy();

        let subnets: Vec<String> = vec![
            "192.168.0".to_string(),
            "10.0.0".to_string(),
            "172.16.0".to_string(),
            "192.168.1".to_string(),
            "192.168.10".to_string(),
        ];

        let subnet: &String = subnets.choose(&mut rng).unwrap();
        let last_octet: i32 = rng.gen_range(1..254);

        Ok(format!("{}.{}", subnet, last_octet))
    }

    pub async fn detect_and_relocate(&self) -> Result<Vec<RelocationEvent>> {
        let nodes: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, RelocatableNode>> = self.nodes.read().await;
        let mut events: Vec<RelocationEvent> = Vec::new();

        for (id, node) in nodes.iter() {
            if node.status == RelocationStatus::Active || node.status == RelocationStatus::Relocated {
                let is_killed: bool = self.check_if_killed(node).await;

                if is_killed {
                    let node_id: Uuid = *id;
                    let old_location: Location = node.location.clone();

                    drop(nodes);

                    let start: Instant = Instant::now();
                    let new_location: Location = self.relocate_node(node_id, RelocationReason::KillDetected).await?;
                    let duration_ms: u64 = start.elapsed().as_millis() as u64;

                    let event: RelocationEvent = RelocationEvent {
                        node_id,
                        old_location,
                        new_location,
                        reason: RelocationReason::KillDetected,
                        timestamp: Instant::now(),
                        duration_ms,
                    };

                    events.push(event);
                    break;
                }
            }
        }

        Ok(events)
    }

    async fn check_if_killed(&self, node: &RelocatableNode) -> bool {
        let addr: String = format!("{}:{}", node.location.address, node.location.port);

        let result: std::prelude::v1::Result<std::prelude::v1::Result<tokio::net::TcpStream, std::io::Error>, tokio::time::error::Elapsed> = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::net::TcpStream::connect(&addr)
        ).await;

        match result {
            Ok(Ok(_)) => {
                self.reset_kill_count(node.id).await;
                false
            }
            _ => {
                self.increment_kill_count(node.id).await;
                true
            }
        }
    }

    async fn reset_kill_count(&self, node_id: Uuid) {
        let mut nodes: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, RelocatableNode>> = self.nodes.write().await;
        if let Some(node) = nodes.get_mut(&node_id) {
            node.kill_count = 0;
            tracing::debug!("✅ Node {} kill count reset", node_id);
        }
    }

    async fn increment_kill_count(&self, node_id: Uuid) {
        let mut nodes: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, RelocatableNode>> = self.nodes.write().await;
        if let Some(node) = nodes.get_mut(&node_id) {
            node.kill_count += 1;
            tracing::warn!("💀 Node {} kill count: {}", node_id, node.kill_count);
        }
    }

    async fn notify_clients(&self, node_id: Uuid, new_location: &Location) -> Result<()> {
        tracing::info!("📡 Notifying clients about relocation of node {} to {}:{}", node_id, new_location.address, new_location.port);
        Ok(())
    }

    pub async fn get_relocation_stats(&self) -> RelocationStats {
        let total: tokio::sync::MutexGuard<'_, u64> = self.metrics.total_relocations.lock().await;
        let successful: tokio::sync::MutexGuard<'_, u64> = self.metrics.successful_relocations.lock().await;
        let failed: tokio::sync::MutexGuard<'_, u64> = self.metrics.failed_relocations.lock().await;
        let times: tokio::sync::MutexGuard<'_, Vec<u64>> = self.metrics.avg_relocation_time.lock().await;

        let avg_time: f64 = if times.is_empty() {
            0.0
        } else {
            times.iter().sum::<u64>() as f64 / times.len() as f64
        };

        let nodes: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, RelocatableNode>> = self.nodes.read().await;
        let pending: u32 = nodes.values().filter(|n: &&RelocatableNode| n.status == RelocationStatus::Relocating || n.status == RelocationStatus::Pending).count() as u32;
        let active: u32 = nodes.values().filter(|n: &&RelocatableNode| n.status == RelocationStatus::Active || n.status == RelocationStatus::Relocated).count() as u32;

        drop(nodes);

        RelocationStats {
            total_relocations: *total,
            successful_relocations: *successful,
            failed_relocations: *failed,
            avg_relocation_time_ms: avg_time,
            active_nodes: active,
            pending_relocations: pending,
        }
    }

    pub async fn start_watcher(&self) {
        let manager: RelocationManager = self.clone();

        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;

                match manager.detect_and_relocate().await {
                    Ok(events) => {
                        if !events.is_empty() {
                            tracing::info!("🔄 {} nodes relocated", events.len());
                        }
                    }
                    Err(e) => {
                        tracing::error!("Relocation error: {}", e);
                    }
                }
            }
        });
    }
    
    pub async fn shutdown(&self) {
        tracing::info!("🛑 Shutting down relocation manager...");
        let mut history: tokio::sync::MutexGuard<'_, Vec<RelocationEvent>> = self.history.lock().await;
        history.clear();
        tracing::info!("✅ Relocation manager shutdown complete");
    }
}

impl RelocationMetrics {
    pub fn new() -> Self {
        Self {
            total_relocations: Arc::new(Mutex::new(0)),
            successful_relocations: Arc::new(Mutex::new(0)),
            failed_relocations: Arc::new(Mutex::new(0)),
            avg_relocation_time: Arc::new(Mutex::new(Vec::with_capacity(1000))),
        }
    }

    pub fn init_metrics() -> Result<()> {
        let addr: SocketAddr = "0.0.0.0:9090"
            .parse()
            .map_err(|e: std::net::AddrParseError| anyhow!("Failed to parse socket address: {}", e))?;

        metrics_exporter_prometheus::PrometheusBuilder::new()
            .with_http_listener(addr)
            .install()
            .map_err(|e: metrics_exporter_prometheus::BuildError| anyhow!("Failed to install Prometheus exporter: {}", e))?;

        tracing::info!("📊 Prometheus metrics endpoint: http://{}/metrics", addr);

        Ok(())
    }

    pub fn record_relocation(&self, duration_ms: u64, successful: bool) {
        counter!("relocations_total").increment(1);

        if successful {
            counter!("relocations_successful").increment(1);
        } else {
            counter!("relocations_failed").increment(1);
        }

        histogram!("relocation_duration_ms").record(duration_ms as f64);
    }

    pub fn update_active_nodes(&self, count: u32) {
        gauge!("active_nodes").set(count as f64);
    }

    pub fn update_pending_relocations(&self, count: u32) {
        gauge!("relocations_pending").set(count as f64);
    }

    pub fn record_kill(&self) {
        counter!("node_kill_count_total").increment(1);
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RelocationStats {
    pub total_relocations: u64,
    pub successful_relocations: u64,
    pub failed_relocations: u64,
    pub avg_relocation_time_ms: f64,
    pub active_nodes: u32,
    pub pending_relocations: u32,
}

impl Clone for RelocationManager {
    fn clone(&self) -> Self {
        Self {
            nodes: Arc::clone(&self.nodes),
            history: Arc::clone(&self.history),
            generator: Arc::clone(&self.generator),
            config: self.config.clone(),
            metrics: Arc::clone(&self.metrics),
        }
    }
}