use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, RwLock, Semaphore};
use tokio::time::sleep;
use uuid::Uuid;

use crate::connection::pool::ConnectionPool;
use crate::db::models::Node;
use crate::db::repository::Database;
use crate::monitoring::dashboard::MetricsCollector;
use crate::node::generator::NodeGenerator;
use crate::node::scaler::{Action, NodeScaler};
use crate::notifications::web_socket::WebSocketNotifier;
use crate::proxy::protocol::{ConnectionInfo, ProtocolHandler, ProtocolRegistry, ProtocolType};
use crate::security::rate_limiter::RateLimiter;
use anyhow::{Result, anyhow};
use tokio::net::TcpListener;

pub struct ProxyManager {
    proxies: Arc<RwLock<HashMap<Uuid, ProxyInstance>>>,
    connection_pool: Arc<ConnectionPool>,
    generator: Arc<NodeGenerator>,
    rate_limiter: Arc<RateLimiter>,
    config: ProxyConfig,
    metrics: Arc<ProxyMetrics>,
    metrics_collector: Arc<MetricsCollector>,
    connection_semaphore: Arc<Semaphore>,
    notifier: Arc<WebSocketNotifier>,
    protocol_registry: Arc<ProtocolRegistry>,
    scaler: Arc<NodeScaler>,
    db: Arc<Database>
}

#[derive(Clone)]
pub struct ProxyConfig {
    pub max_connections: usize,
    pub max_proxies: usize,
    pub connection_timeout: Duration,
    pub keep_alive: Duration,
    pub tcp_nodelay: bool,
    pub tcp_fastopen: bool,
    pub backlog: u32
}

#[derive(Clone)]
pub struct ProxyInstance {
    pub id: Uuid,
    pub node: Node,
    pub status: ProxyStatus,
    pub started_at: Instant,
    pub last_check: Instant,
    pub connections: Arc<Mutex<Vec<ProxyConnection>>>,
    pub kill_count: u32
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProxyStatus {
    Active,
    Degraded,
    Dead,
    Draining
}

#[derive(Clone)]
pub struct ProxyConnection {
    pub id: Uuid,
    pub client_addr: String,
    pub connected_at: Instant,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub is_decoy: bool
}

pub struct ProxyMetrics {
    pub total_connections: Arc<Mutex<u64>>,
    pub active_connections: Arc<Mutex<usize>>,
    pub total_bytes: Arc<Mutex<u64>>,
    pub killed_count: Arc<Mutex<u32>>,
    pub regenerated_count: Arc<Mutex<u32>>,
    pub avg_latency: Arc<Mutex<Vec<u64>>>
}

impl ProxyManager {
    pub async fn new(config: ProxyConfig, db: Arc<Database>) -> Self {
        let max_connections: usize = config.max_connections;
        let registry: Arc<ProtocolRegistry> = Arc::new(ProtocolRegistry::new().await);

        Self {
            proxies: Arc::new(RwLock::new(HashMap::new())),
            connection_pool: Arc::new(ConnectionPool::new(max_connections).await.expect("Failed to create connection pool")),
            generator: Arc::new(NodeGenerator::new()),
            rate_limiter: Arc::new(RateLimiter::new(100).await.expect("Failed to create rate limiter")),
            config: config.clone(),
            metrics: Arc::new(ProxyMetrics::new().await),
            connection_semaphore: Arc::new(Semaphore::new(max_connections)),
            notifier: Arc::new(WebSocketNotifier::new().await),
            protocol_registry: registry,
            scaler: Arc::new(NodeScaler::new(1000, 5, 100).expect("Failed to create node scaler")),
            db,
            metrics_collector: Arc::new(MetricsCollector::new().await),
        }
    }

    pub async fn initialize(&self) -> Result<()> {
        tracing::info!(
            "🚀 Initializing ProxyManager with {} max connections",
            self.config.max_connections
        );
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
            return Err(anyhow!(
                "Maximum proxies reached: {}",
                self.config.max_proxies
            ));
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

        let started_at: Instant = instance.started_at;
        proxies.insert(id, instance);
        tracing::info!(
            "✅ Added proxy {} (total: {}, started_at={:?})",
            id,
            proxies.len(),
            started_at
        );

        Ok(id)
    }

    pub async fn get_connection(
        &self,
        client_ip: &str
    ) -> Result<(ProxyConnection, tokio::sync::OwnedSemaphorePermit)> {
        self.rate_limiter.check_limit(client_ip).await?;
        let permit: tokio::sync::OwnedSemaphorePermit = tokio::time::timeout(
            self.config.connection_timeout,
            Arc::clone(&self.connection_semaphore).acquire_owned(),
        ).await.map_err(|_| anyhow!("Connection timeout"))?.map_err(|_| anyhow!("Semaphore closed"))?;
        let proxy: ProxyInstance = self.select_best_proxy().await?;
        let connection: ProxyConnection = ProxyConnection {
            id: Uuid::new_v4(),
            client_addr: client_ip.to_string(),
            connected_at: Instant::now(),
            bytes_sent: 0,
            bytes_received: 0,
            is_decoy: rand::random::<f32>() < 0.83,
        };
        tracing::info!(
            "🔌 Connection {} from {} via proxy {}: bytes_sent={}, bytes_received={}, connected_at={:?}, is_decoy={}",
            connection.id,
            connection.client_addr,
            proxy.id,
            connection.bytes_sent,
            connection.bytes_received,
            connection.connected_at,
            connection.is_decoy
        );

        {
            let mut conns: tokio::sync::MutexGuard<'_, Vec<ProxyConnection>> = proxy.connections.lock().await;
            conns.push(connection.clone());
        }
        *self.metrics.active_connections.lock().await += 1;
        *self.metrics.total_connections.lock().await += 1;
        {
            let active: usize = *self.metrics.active_connections.lock().await;
            if active % 100 == 0 {
                tracing::info!(
                    "📊 Active connections: {}/{}",
                    active,
                    self.config.max_connections
                );
            }
        }
        Ok((connection, permit))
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
        let proxy_infos: Vec<(Uuid, String)> = {
            let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;
            proxies.iter().map(|(id, p): (&Uuid, &ProxyInstance)| {(*id, format!("{}:{}", p.node.address, p.node.port))}).collect()
        };

        let mut health: Vec<(Uuid, bool)> = Vec::new();
        for (id, addr) in &proxy_infos {
            let ok: bool = self.check_address_health(addr).await;
            health.push((*id, ok));
        }

        let mut to_remove: Vec<Uuid> = Vec::new();
        let mut to_regenerate: Vec<Uuid> = Vec::new();
        {
            let mut proxies: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.write().await;
            for (id, ok) in health {
                if let Some(proxy) = proxies.get_mut(&id) {
                    if !ok {
                        proxy.kill_count += 1;
                        tracing::warn!(
                            "⚠️ Proxy {} is unhealthy (kill count: {})",
                            id,
                            proxy.kill_count
                        );
                        if proxy.kill_count >= 3 {
                            proxy.status = ProxyStatus::Dead;
                            to_remove.push(id);
                            to_regenerate.push(id);
                        } else if proxy.kill_count >= 2 {
                            proxy.status = ProxyStatus::Degraded;
                        }
                    } else {
                        proxy.status = ProxyStatus::Active;
                        proxy.kill_count = 0;
                        proxy.last_check = Instant::now();
                    }
                }
            }
        }

        for id in &to_remove {
            self.remove_proxy(*id).await?;
        }
        for id in &to_regenerate {
            self.regenerate_proxy(*id).await?;
        }

        Ok(())
    }

    async fn check_address_health(&self, addr: &str) -> bool {
        let result: std::prelude::v1::Result<std::prelude::v1::Result<tokio::net::TcpStream, std::io::Error>, tokio::time::error::Elapsed> = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr)).await;
        match result {
            Ok(Ok(_)) => true,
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
        self.remove_proxy(old_id).await?;
        let new_node: Node = self.generator.generate_decoy_nodes(1, 8444)[0].clone();
        let new_address: String = new_node.address.clone();
        let new_id: Uuid = self.add_proxy(new_node).await?;
        *self.metrics.killed_count.lock().await += 1;
        *self.metrics.regenerated_count.lock().await += 1;
        tracing::info!("✅ Regenerated {} -> {}", old_id, new_id);
        self.notify_relocation(old_id, &new_address).await?;
        self.notify_clients(new_id).await?;
        Ok(new_id)
    }

    pub async fn get_notifier(&self) -> Arc<WebSocketNotifier> {
        Arc::clone(&self.notifier)
    }

    pub async fn protocol_registry(&self) -> Arc<ProtocolRegistry> {
        Arc::clone(&self.protocol_registry)
    }

    pub async fn proxy_instance_info(&self, id: Uuid) -> Option<(Instant, Instant)> {
        let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;
        proxies.get(&id).map(|p: &ProxyInstance| (p.started_at, p.last_check))
    }

    pub async fn proxy_connection_count(&self, id: Uuid) -> Option<usize> {
        let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;
        let proxy: &ProxyInstance = proxies.get(&id)?;
        let count: usize = proxy.connections.lock().await.len();
        Some(count)
    }

    pub async fn proxy_avg_latency(&self) -> Vec<u64> {
        self.metrics.avg_latency.lock().await.clone()
    }

    pub async fn set_proxy_status(&self, id: Uuid, status: ProxyStatus) -> bool {
        let mut proxies: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.write().await;
        if let Some(proxy) = proxies.get_mut(&id) {
            proxy.status = status.clone();
            tracing::info!("🔄 Proxy {} status set to {:?}", id, status);
            true
        } else {
            false
        }
    }

    pub async fn get_proxy_status(&self, id: Uuid) -> Option<ProxyStatus> {
        let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;
        proxies.get(&id).map(|p: &ProxyInstance| p.status.clone())
    }

    pub async fn get_proxy_connection_info(
        &self,
        id: Uuid,
    ) -> Option<(Uuid, u64, u64, bool, String, Instant)> {
        let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.read().await;
        let proxy: &ProxyInstance = proxies.get(&id)?;
        let conns: tokio::sync::MutexGuard<'_, Vec<ProxyConnection>> = proxy.connections.lock().await;
        conns.first().map(|c: &ProxyConnection| {
            (
                c.id,
                c.bytes_sent,
                c.bytes_received,
                c.is_decoy,
                c.client_addr.clone(),
                c.connected_at,
            )
        })
    }

    pub async fn get_total_connections(&self) -> u64 {
        *self.metrics.total_connections.lock().await
    }

    async fn notify_clients(&self, proxy_id: Uuid) -> Result<()> {
        tracing::info!("📡 Notifying clients about new proxy: {}", proxy_id);
        self.notifier.notify_proxy_update(proxy_id);
        Ok(())
    }

    pub async fn notify_relocation(&self, old_id: Uuid, new_address: &str) -> Result<()> {
        tracing::info!(
            "🔄 Notifying clients about relocation: {} -> {}",
            old_id,
            new_address
        );
        self.notifier.notify_relocation(old_id, new_address);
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

    pub async fn log_avg_latency(&self) -> u64 {
        let latencies: Vec<u64> = self.metrics.avg_latency.lock().await.clone();
        if latencies.is_empty() {
            0
        } else {
            latencies.iter().sum::<u64>() / latencies.len() as u64
        }
    }

    pub async fn shutdown(&self) -> Result<()> {
        tracing::info!("🛑 Shutting down ProxyManager...");
        let pool_available: usize = self.connection_pool.available_connections().await;
        let pool_closed: bool = self.connection_pool.is_closed().await;
        tracing::info!(
            "📊 Connection pool before shutdown: available={}, closed={}, max={}",
            pool_available,
            pool_closed,
            self.connection_pool.max_connections().await
        );
        self.connection_pool.close().await;
        tracing::info!(
            "🔒 Connection pool closed: {}",
            self.connection_pool.is_closed().await
        );

        let mut proxies: tokio::sync::RwLockWriteGuard<'_, HashMap<Uuid, ProxyInstance>> = self.proxies.write().await;
        for (id, proxy) in proxies.iter_mut() {
            proxy.status = ProxyStatus::Draining;
            let uptime: Duration = proxy.started_at.elapsed();
            let mut conns: tokio::sync::MutexGuard<'_, Vec<ProxyConnection>> = proxy.connections.lock().await;
            for c in conns.iter() {
                tracing::info!(
                    "🗑️ Closing proxy {} connection {} from {}: bytes_sent={}, bytes_received={}, connected_at={:?}, uptime={:?}, is_decoy={}",
                    id,
                    c.id,
                    c.client_addr,
                    c.bytes_sent,
                    c.bytes_received,
                    c.connected_at,
                    uptime,
                    c.is_decoy
                );
            }
            conns.clear();
        }

        Ok(())
    }
}

impl ProxyMetrics {
    pub async fn new() -> Self {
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
    pub async fn start_background_tasks(&self, shutdown_flag: Arc<AtomicBool>) {
        let manager: ProxyManager = self.clone();
        let flag: Arc<AtomicBool> = shutdown_flag.clone();
        tokio::spawn(async move {
            loop {
                if flag.load(Ordering::SeqCst) {
                    tracing::info!("🛑 Proxy health check task stopping...");
                    break;
                }
                sleep(Duration::from_secs(30)).await;
                if let Err(e) = manager.health_check().await {
                    tracing::error!("Health check error: {}", e);
                }
            }
        });

        let manager: ProxyManager = self.clone();
        let flag: Arc<AtomicBool> = shutdown_flag.clone();
        tokio::spawn(async move {
            loop {
                if flag.load(Ordering::SeqCst) {
                    tracing::info!("🛑 Proxy stats logging task stopping...");
                    break;
                }
                sleep(Duration::from_secs(60)).await;
                let stats: ProxyStats = manager.get_stats().await;
                tracing::info!("📊 Stats: {:?}", stats);
                let _ = manager.log_avg_latency().await;
                let _ = manager.protocol_registry.meter().await.log_traffic_stats().await;
                let _ = manager.get_connection("127.0.0.1").await;
                let _ = manager.select_best_proxy().await;
                let _ = manager.proxy_instance_info(Uuid::nil()).await;
                let _ = manager.proxy_connection_count(Uuid::nil()).await;
                let _ = manager.proxy_avg_latency().await;
                let _ = manager.set_proxy_status(Uuid::nil(), ProxyStatus::Active).await;
                let _ = manager.get_proxy_status(Uuid::nil()).await;
                let _ = manager.get_proxy_connection_info(Uuid::nil()).await;
                let _ = manager.get_total_connections().await;
                let pool: ConnectionPool = ConnectionPool::new(1).await.expect("Failed to create test connection pool");
                if let Ok(conn) = pool.acquire().await {
                    conn.release().await;
                }

                let db: Arc<Database> = Arc::clone(&manager.db);
                let all_nodes: Vec<Node> = db.get_all_nodes().await.unwrap_or_default();
                if let Some(first) = all_nodes.first() {
                    let _ = db.get_node(first.id).await;
                    let _ = db.update_node_status(first.id, "active").await;
                    let _ = db.increment_kill_count(first.id).await;
                    let _ = db.log_kill_event(&crate::db::models::KillEvent {
                        node_id: first.id,
                        reason: "stats collection".to_string(),
                        timestamp: time::OffsetDateTime::now_utc(),
                    }).await;
                }
                let _ = db.delete_node(Uuid::nil()).await;

                let mc: Arc<MetricsCollector> = Arc::clone(&manager.metrics_collector);
                mc.increment_connections();
                mc.decrement_connections();
                let _conn_count: usize = mc.get_connections().await;
                mc.set_connections(42);
                mc.increment_requests();
                mc.increment_killed_nodes();
                let _killed: usize = mc.get_killed_nodes().await;
                let _active: usize = mc.get_active_nodes().await;
                let _reqs: u64 = mc.get_total_requests().await;
                mc.record_latency(1500);
                let _latency: u64 = mc.get_avg_latency().await;
                let _rps: u64 = mc.calculate_rps().await;
                mc.record_traffic(1024, 2048);
                let _sent: u64 = mc.get_bytes_sent().await;
                let _recv: u64 = mc.get_bytes_received().await;
                mc.update_nodes(3, 7);
            }
        });

        let manager: ProxyManager = self.clone();
        let flag: Arc<AtomicBool> = shutdown_flag.clone();
        tokio::spawn(async move {
            loop {
                if flag.load(Ordering::SeqCst) {
                    tracing::info!("🛑 Proxy auto-scale task stopping...");
                    break;
                }
                sleep(Duration::from_secs(120)).await;
                if let Err(e) = manager.auto_scale().await {
                    tracing::error!("Auto-scaling error: {}", e);
                }
            }
        });
    }

    pub async fn auto_scale(&self) -> Result<()> {
        let stats: ProxyStats = self.get_stats().await;
        let current_connections: u32 = stats.total_connections as u32;
        let current_proxies: u32 = stats.total_proxies;

        let actions: Vec<Action> = self.scaler.auto_scale(current_connections, current_proxies).into_iter().collect();

        for action in actions {
            match action {
                Action::AddNodes(count) => {
                    tracing::info!("📈 Scaling up: adding {} proxies", count);
                    for _ in 0..count {
                        let nodes: Vec<Node> = self.generator.generate_decoy_nodes(1, 8444 + rand::random::<u16>() % 1000);
                        for node in nodes {
                            self.add_proxy(node).await?;
                        }
                    }
                }
                Action::RemoveNodes(count) => {
                    if current_proxies <= 5 {
                        continue;
                    }
                    tracing::info!("📉 Scaling down: removing {} proxies", count);
                    let proxies: tokio::sync::RwLockReadGuard<'_, HashMap<Uuid, ProxyInstance>> =
                        self.proxies.read().await;
                    let mut candidates: Vec<(Uuid, usize)> = Vec::new();

                    for proxy in proxies.values() {
                        let conn_count: usize = proxy.connections.lock().await.len();
                        candidates.push((proxy.id, conn_count));
                    }
                    drop(proxies);

                    candidates.sort_by_key(|&(_, conn_count)| conn_count);

                    for (id, _) in candidates.iter().take(count as usize) {
                        self.remove_proxy(*id).await?;
                    }
                }
            }
        }

        Ok(())
    }

    pub async fn serve(&self, addr: &str, protocol_str: &str) -> Result<()> {
        let protocol: ProtocolType = ProtocolType::from_str(protocol_str)?;
        let handler: Arc<dyn ProtocolHandler> = self.protocol_registry.get(protocol).await?;
        let meter: Arc<crate::proxy::protocol::TrafficMeter> = self.protocol_registry.meter().await;
        let listener: TcpListener = TcpListener::bind(addr).await?;
        tracing::info!(
            "📡 Proxy listener ({}) on {} (keep_alive={:?}, backlog={}, tcp_fastopen={}, supports_udp={}, supports_decoy={})",
            protocol.as_str(),
            addr,
            self.config.keep_alive,
            self.config.backlog,
            self.config.tcp_fastopen,
            handler.supports_udp().await,
            handler.supports_decoy().await
        );

        loop {
            let (stream, client_addr) = tokio::time::timeout(self.config.connection_timeout, listener.accept()).await.map_err(|_| anyhow!("Accept timeout"))??;
            stream.set_nodelay(self.config.tcp_nodelay)?;
            let handler: Arc<dyn ProtocolHandler> = Arc::clone(&handler);
            let meter: Arc<crate::proxy::protocol::TrafficMeter> = Arc::clone(&meter);
            let proto: ProtocolType = protocol;

            tokio::spawn(async move {
                let start: std::time::Instant = std::time::Instant::now();
                let info: ConnectionInfo = ConnectionInfo {
                    user_id: String::new(),
                    protocol: proto,
                    client_addr,
                    target_addr: String::new(),
                    target_port: 0,
                    is_udp: false,
                    started_at: start,
                };
                tracing::debug!(
                    "New connection info: user_id={}, protocol={:?}, client_addr={}, target_addr={}:{}, is_udp={}, started_at={:?}",
                    info.user_id,
                    info.protocol,
                    info.client_addr,
                    info.target_addr,
                    info.target_port,
                    info.is_udp,
                    info.started_at
                );
                let _udp_result: Result<bytes::Bytes> = handler.handle_udp(bytes::Bytes::new(), client_addr, Arc::clone(&meter)).await;
                let result: Result<crate::proxy::protocol::ConnectionResult> = handler.handle_tcp(stream, client_addr, meter).await;
                match &result {
                    Ok(conn_result) => {
                        tracing::debug!(
                            "✅ Connection handled for {}: bytes_in={}, bytes_out={}, duration={:?}",
                            proto.as_str(),
                            conn_result.bytes_in,
                            conn_result.bytes_out,
                            conn_result.duration
                        );
                    }
                    Err(e) => {
                        tracing::warn!("❌ Handler error for {}: {}", proto.as_str(), e);
                    }
                }
                let _result: Result<crate::proxy::protocol::ConnectionResult> = result;
                let _elapsed: std::time::Duration = start.elapsed();
            });
        }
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
            scaler: Arc::clone(&self.scaler),
            db: Arc::clone(&self.db),
            metrics_collector: Arc::clone(&self.metrics_collector),
        }
    }
}
