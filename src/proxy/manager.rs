use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, RwLock, Semaphore};
use tokio::time::sleep;
use uuid::Uuid;

use crate::db::models::Node;
use crate::node::generator::NodeGenerator;
use crate::connection::pool::ConnectionPool;
use crate::security::rate_limiter::RateLimiter;
use crate::notifications::web_socket::WebSocketNotifier;
use crate::proxy::protocol::{ProtocolRegistry, ProtocolType, TrafficMeter};
use anyhow::{Result, anyhow};

pub struct ProxyManager {
    proxies: Arc<RwLock<HashMap<Uuid, ProxyInstance>>>,
    connection_pool: Arc<ConnectionPool>,
    generator: Arc<NodeGenerator>,
    rate_limiter: Arc<RateLimiter>,
    config: ProxyConfig,
    metrics: Arc<ProxyMetrics>,
    connection_semaphore: Arc<Semaphore>,
    notifier: Arc<WebSocketNotifier>,
    protocol_registry: Arc<ProtocolRegistry>,
}

#[derive(Clone)]
pub struct ProxyConfig {
    pub max_connections: usize,
    pub max_proxies: usize,
    pub connection_timeout: Duration,
    pub keep_alive: Duration,
    pub tcp_nodelay: bool,
    pub tcp_fastopen: bool,
    pub backlog: u32,
}

#[derive(Clone)]
pub struct ProxyInstance {
    pub id: Uuid,
    pub node: Node,
    pub status: ProxyStatus,
    pub started_at: Instant,
    pub last_check: Instant,
    pub connections: Arc<Mutex<Vec<ProxyConnection>>>,
    pub kill_count: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProxyStatus {
    Active,
    Degraded,
    Dead,
    Draining,
}

#[derive(Clone)]
pub struct ProxyConnection {
    pub id: Uuid,
    pub client_addr: String,
    pub connected_at: Instant,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub is_decoy: bool,
}

pub struct ProxyMetrics {
    pub total_connections: Arc<Mutex<u64>>,
    pub active_connections: Arc<Mutex<usize>>,
    pub total_bytes: Arc<Mutex<u64>>,
    pub killed_count: Arc<Mutex<u32>>,
    pub regenerated_count: Arc<Mutex<u32>>,
    pub avg_latency: Arc<Mutex<Vec<u64>>>,
}

impl ProxyManager {
    pub async fn new(config: ProxyConfig) -> Self {
        let max_connections: usize = config.max_connections;
        let meter: Arc<TrafficMeter> = Arc::new(TrafficMeter::new());
        let registry: Arc<ProtocolRegistry> = Arc::new(ProtocolRegistry::new());

        Self {
            proxies: Arc::new(RwLock::new(HashMap::new())),
            connection_pool: Arc::new(ConnectionPool::new(max_connections)),
            generator: Arc::new(NodeGenerator::new()),
            rate_limiter: Arc::new(RateLimiter::new(100)),
            config: config.clone(),
            metrics: Arc::new(ProxyMetrics::new()),
            connection_semaphore: Arc::new(Semaphore::new(max_connections)),
            notifier: Arc::new(WebSocketNotifier::new()),
            protocol_registry: registry,
        }
    }

    pub async fn initialize(&self) -> Result<()> {
        tracing::info!("🚀 Initializing ProxyManager with {} max connections", self.config.max_connections);
        let initial_nodes: Vec<Node> = self.generator.generate_initial_set(5);

        for node in initial_nodes {
            self.add_proxy(node).await?;
        }

        tracing::info!("✅ Initialized {} proxies", self.proxies.read().await.len());
        Ok(())
    }

    pub async fn add_proxy(&self, node: Node) -> Result<Uuid> {
        let id: Uuid = node.id;

        let mut proxies: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.write().await;

        if proxies.len() >= self.config.max_proxies {
            return Err(anyhow!("Maximum proxies reached: {}", self.config.max_proxies));
        }

        let instance: ProxyInstance = ProxyInstance {
            id,
            node,
            status: ProxyStatus::Active,
            started_at: Instant::now(),
            last_check: Instant::now(),
            connections: Arc::new(Mutex::new(Vec::new())),
            kill_count: 0,
        };

        proxies.insert(id, instance);
        tracing::info!("✅ Added proxy {} (total: {})", id, proxies.len());

        Ok(id)
    }

    pub async fn get_connection(&self, client_ip: &str) -> Result<ProxyConnection> {
        self.rate_limiter.check_limit(client_ip).await?;
        let _permit: std::prelude::v1::Result<tokio::sync::SemaphorePermit<'_>, tokio::sync::AcquireError> = tokio::time::timeout(
            Duration::from_secs(5),
            self.connection_semaphore.acquire()
        ).await.map_err(|_| anyhow!("Connection timeout"))?;
        let proxy: ProxyInstance = self.select_best_proxy().await?;
        let connection: ProxyConnection = ProxyConnection {
            id: Uuid::new_v4(),
            client_addr: client_ip.to_string(),
            connected_at: Instant::now(),
            bytes_sent: 0,
            bytes_received: 0,
            is_decoy: rand::random::<f32>() < 0.83,
        };

        {
            let mut conns: tokio::sync::MutexGuard<'_, Vec<ProxyConnection>> = proxy.connections.lock().await;
            conns.push(connection.clone());
        }

        *self.metrics.active_connections.lock().await += 1;
        *self.metrics.total_connections.lock().await += 1;

        {
            let active: usize = *self.metrics.active_connections.lock().await;
            if active % 100 == 0 {
                tracing::info!("📊 Active connections: {}/{}", active, self.config.max_connections);
            }
        }

        Ok(connection)
    }

    async fn select_best_proxy(&self) -> Result<ProxyInstance> {
        let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;

        let mut best: Option<ProxyInstance> = None;
        let mut min_connections: usize = usize::MAX;

        for (_, proxy) in proxies.iter() {
            if proxy.status != ProxyStatus::Active && proxy.status != ProxyStatus::Degraded {
                continue;
            }

            let conn_count: usize = proxy.connections.lock().await.len();

            if conn_count < min_connections {
                min_connections = conn_count;
                best = Some(proxy.clone());
            }
        }

        best.ok_or_else(|| anyhow!("No active proxies available"))
    }

    pub async fn health_check(&self) -> Result<()> {
        let mut proxies: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.write().await;
        let mut to_remove: Vec<Uuid> = Vec::new();
        let mut to_regenerate: Vec<Uuid> = Vec::new();

        for (id, proxy) in proxies.iter_mut() {
            let is_healthy: bool = self.check_proxy_health(proxy).await;

            if !is_healthy {
                proxy.kill_count += 1;
                tracing::warn!("⚠️ Proxy {} is unhealthy (kill count: {})", id, proxy.kill_count);

                if proxy.kill_count >= 3 {
                    to_remove.push(*id);
                    to_regenerate.push(*id);
                } else if proxy.kill_count >= 2 {
                    proxy.status = ProxyStatus::Degraded;
                }
            } else {
                proxy.status = ProxyStatus::Active;
                proxy.kill_count = 0;
            }
        }

        drop(proxies);

        for id in &to_remove {
            self.remove_proxy(*id).await?;
        }

        for id in &to_regenerate {
            self.regenerate_proxy(*id).await?;
        }

        Ok(())
    }

    async fn check_proxy_health(&self, proxy: &ProxyInstance) -> bool {
        let addr: String = format!("{}:{}", proxy.node.address, proxy.node.port);
        let result: std::prelude::v1::Result<std::prelude::v1::Result<tokio::net::TcpStream, std::io::Error>, tokio::time::error::Elapsed> = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::TcpStream::connect(&addr)
        ).await;

        match result {
            Ok(Ok(_)) => {
                let conn_count: usize = proxy.connections.lock().await.len();
                if conn_count > 1000 {
                    tracing::warn!("⚠️ Proxy {} has {} connections (overload)", proxy.id, conn_count);
                    return false;
                }
                true
            }
            _ => false,
        }
    }

    pub async fn remove_proxy(&self, id: Uuid) -> Result<()> {
        let mut proxies: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.write().await;

        if let Some(proxy) = proxies.remove(&id) {
            let mut conns: tokio::sync::MutexGuard<'_, Vec<ProxyConnection>> = proxy.connections.lock().await;
            conns.clear();
            tracing::info!("🗑️ Removed proxy {}", id);
        }

        Ok(())
    }

    pub async fn regenerate_proxy(&self, old_id: Uuid) -> Result<Uuid> {
        tracing::info!("🔄 Regenerating proxy {}", old_id);
        let new_node: Node = self.generator.generate_decoy_nodes(1, 8444)[0].clone();
        let new_id: Uuid = self.add_proxy(new_node).await?;
        *self.metrics.killed_count.lock().await += 1;
        *self.metrics.regenerated_count.lock().await += 1;
        tracing::info!("✅ Regenerated {} -> {}", old_id, new_id);
        self.notify_clients(new_id).await?;
        Ok(new_id)
    }

    pub fn get_notifier(&self) -> Arc<WebSocketNotifier> {
        Arc::clone(&self.notifier)
    }

    pub fn protocol_registry(&self) -> Arc<ProtocolRegistry> {
        Arc::clone(&self.protocol_registry)
    }

    async fn notify_clients(&self, proxy_id: Uuid) -> Result<()> {
        tracing::info!("📡 Notifying clients about new proxy: {}", proxy_id);
        self.notifier.notify_proxy_update(proxy_id);
        Ok(())
    }

    pub async fn get_stats(&self) -> ProxyStats {
        let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;
        let mut total_connections: usize = 0;
        let mut active_proxies: u32 = 0;
        let mut degraded_proxies: u32 = 0;
        let mut dead_proxies: u32 = 0;
        let mut total_kills: u32 = 0;

        for proxy in proxies.values() {
            total_connections += proxy.connections.lock().await.len();

            match proxy.status {
                ProxyStatus::Active => active_proxies += 1,
                ProxyStatus::Degraded => degraded_proxies += 1,
                ProxyStatus::Dead => dead_proxies += 1,
                ProxyStatus::Draining => {}
            }

            total_kills += proxy.kill_count;
        }

        ProxyStats {
            total_proxies: proxies.len() as u32,
            active_proxies,
            degraded_proxies,
            dead_proxies,
            total_connections,
            total_kills,
            max_connections: self.config.max_connections as u32,
            active_connections: *self.metrics.active_connections.lock().await as u32,
            total_bytes: *self.metrics.total_bytes.lock().await,
            killed_total: *self.metrics.killed_count.lock().await,
            regenerated_total: *self.metrics.regenerated_count.lock().await,
        }
    }

    pub async fn shutdown(&self) -> Result<()> {
        tracing::info!("🛑 Shutting down ProxyManager...");
        let proxies: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.write().await;
        for (id, proxy) in proxies.iter() {
            tracing::info!("🗑️ Closing proxy {}", id);
            let mut conns: tokio::sync::MutexGuard<'_, Vec<ProxyConnection>> = proxy.connections.lock().await;
            conns.clear();
        }

        Ok(())
    }
}

impl ProxyMetrics {
    pub fn new() -> Self {
        Self {
            total_connections: Arc::new(Mutex::new(0)),
            active_connections: Arc::new(Mutex::new(0)),
            total_bytes: Arc::new(Mutex::new(0)),
            killed_count: Arc::new(Mutex::new(0)),
            regenerated_count: Arc::new(Mutex::new(0)),
            avg_latency: Arc::new(Mutex::new(Vec::with_capacity(1000))),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ProxyStats {
    pub total_proxies: u32,
    pub active_proxies: u32,
    pub degraded_proxies: u32,
    pub dead_proxies: u32,
    pub total_connections: usize,
    pub total_kills: u32,
    pub max_connections: u32,
    pub active_connections: u32,
    pub total_bytes: u64,
    pub killed_total: u32,
    pub regenerated_total: u32,
}

impl ProxyManager {
    pub async fn start_background_tasks(&self) {
        let manager: ProxyManager = self.clone();
        tokio::spawn(async move {
            let manager: ProxyManager = manager.clone();
            loop {
                sleep(Duration::from_secs(30)).await;
                if let Err(e) = manager.health_check().await {
                    tracing::error!("Health check error: {}", e);
                }
            }
        });

        let manager: ProxyManager = self.clone();
        tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(60)).await;
                let stats: ProxyStats = manager.get_stats().await;
                tracing::info!("📊 Stats: {:?}", stats);
            }
        });

        let manager: ProxyManager = self.clone();
        tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(120)).await;
                if let Err(e) = manager.auto_scale().await {
                    tracing::error!("Auto-scaling error: {}", e);
                }
            }
        });
    }

    async fn auto_scale(&self) -> Result<()> {
        let stats: ProxyStats = self.get_stats().await;
        let current_connections: u32 = stats.total_connections as u32;
        let target_connections_per_proxy: u32 = 1000;

        let required_proxies: u32 = (current_connections / target_connections_per_proxy) + 1;
        let current_proxies: u32 = stats.total_proxies;

        if required_proxies > current_proxies {
            let to_add: u32 = required_proxies - current_proxies;
            tracing::info!("📈 Scaling up: adding {} proxies", to_add);

            for _ in 0..to_add {
                let nodes: Vec<Node> = self.generator.generate_decoy_nodes(1, 8444 + rand::random::<u16>() % 1000);
                for node in nodes {
                    self.add_proxy(node).await?;
                }
            }
        } else if required_proxies < current_proxies && current_proxies > 5 {
            let to_remove: u32 = current_proxies - required_proxies;
            tracing::info!("📉 Scaling down: removing {} proxies", to_remove);
            let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;
            let mut candidates: Vec<(Uuid, usize)> = Vec::new();

            for proxy in proxies.values() {
                let conn_count: usize = proxy.connections.lock().await.len();
                candidates.push((proxy.id, conn_count));
            }
            drop(proxies);

            candidates.sort_by_key(|&(_, conn_count)| conn_count);

            for (id, _) in candidates.iter().take(to_remove as usize) {
                self.remove_proxy(*id).await?;
            }
        }

        Ok(())
    }
}

impl Clone for ProxyManager {
    fn clone(&self) -> Self {
        Self {
            proxies: Arc::clone(&self.proxies),
            connection_pool: Arc::clone(&self.connection_pool),
            generator: Arc::clone(&self.generator),
            rate_limiter: Arc::clone(&self.rate_limiter),
            config: self.config.clone(),
            metrics: Arc::clone(&self.metrics),
            connection_semaphore: Arc::clone(&self.connection_semaphore),
            notifier: Arc::clone(&self.notifier),
            protocol_registry: Arc::clone(&self.protocol_registry),
        }
    }
}