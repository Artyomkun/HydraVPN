use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use anyhow::Result;
use dashmap::{DashMap, mapref::entry::Entry};
use rand::TryRng;
use rand::rngs::SysRng;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use time;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::signal;
use tokio::sync::{Mutex, Semaphore, mpsc};
use tracing_subscriber;
use uuid::Uuid;

use hydravpn::api::create_routes;
use hydravpn::api::mobile::MobileState;
use hydravpn::config::HydraConfig;
use hydravpn::connection::backpressure::{BackpressureConfig, BackpressureManager, ConnectionAction, NoopGpuTelemetry, SystemMetrics};
use hydravpn::connection::pool::ConnectionPool;
use hydravpn::db::repository::Database;
use hydravpn::monitoring::dashboard::MetricsCollector;
use hydravpn::node::generator::NodeGenerator;
use hydravpn::node::pool::NodePool;
use hydravpn::node::scaler::NodeScaler;
use hydravpn::node::watcher::NodeWatcher;
use hydravpn::notifications::web_socket::WebSocketNotifier;
use hydravpn::proxy::manager::ProxyManager;
use hydravpn::proxy::protocol::{ProtocolRegistry, TrafficMeter, register_wireguard};
use hydravpn::proxy::{Hysteria2Handler, ShadowsocksHandler, TrojanHandler, VlessHandler};
use hydravpn::relocation::RelocationManager;
use hydravpn::security::rate_limiter::RateLimiter;

const MAX_PACKETS_PER_CONNECTION: usize = 1000;
const MAX_TOTAL_BYTES_PER_CONNECTION: usize = 10 * 1024 * 1024;
const TUNNEL_READ_TIMEOUT_SECS: u64 = 30;
const TUNNEL_AUTH_TOKEN: &[u8; 16] = b"HYDRAVPN_TUNNEL_";

#[derive(Debug)]
struct NonceTracker {
    used: DashMap<[u8; 12], Instant>,
}

impl NonceTracker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            used: DashMap::new(),
        })
    }

    async fn claim(&self, nonce: &[u8; 12]) -> bool {
        let now: Instant = Instant::now();
        if self.used.len() >= 10000 {
            return false;
        }
        match self.used.entry(*nonce) {
            Entry::Occupied(_) => false,
            Entry::Vacant(e) => {
                e.insert(now);
                true
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CpuStats {
    prev_total: u64,
    prev_idle: u64,
}

impl CpuStats {
    fn new() -> Self {
        Self {
            prev_total: 0,
            prev_idle: 0,
        }
    }
}

#[derive(Debug)]
struct SystemSnapshot {
    metrics: Mutex<(f32, f32)>, // (cpu_load, memory_usage)
}

impl SystemSnapshot {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            metrics: Mutex::new((0.0, 0.0)),
        })
    }

    async fn update_periodically(self: Arc<Self>, shutdown: Arc<AtomicBool>) {
        let mut cpu_stats: CpuStats = CpuStats::new();
        loop {
            if shutdown.load(Ordering::SeqCst) {
                break;
            }
            let cpu: f32 = read_cpu_load_delta(&mut cpu_stats).await.unwrap_or(0.0);
            let mem: f32 = read_memory_usage().await.unwrap_or(0.0);
            *self.metrics.lock().await = (cpu, mem);
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}

async fn read_cpu_load_delta(stats: &mut CpuStats) -> Result<f32> {
    let content: String = tokio::fs::read_to_string("/proc/stat").await?;
    let line: &str = content.lines().next().unwrap_or("");
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 5 {
        return Ok(0.0);
    }
    let user: u64 = parts[1].parse().unwrap_or(0);
    let nice: u64 = parts[2].parse().unwrap_or(0);
    let system: u64 = parts[3].parse().unwrap_or(0);
    let idle: u64 = parts[4].parse().unwrap_or(0);
    let total: u64 = user + nice + system + idle;
    let prev_total: u64 = stats.prev_total;
    let prev_idle: u64 = stats.prev_idle;
    let total_delta: u64 = total.saturating_sub(prev_total);
    let idle_delta: u64 = idle.saturating_sub(prev_idle);
    stats.prev_total = total;
    stats.prev_idle = idle;
    if total_delta == 0 {
        return Ok(0.0);
    }
    Ok(1.0 - (idle_delta as f64 / total_delta as f64) as f32)
}

async fn read_memory_usage() -> Result<f32> {
    let content: String = tokio::fs::read_to_string("/proc/meminfo").await?;
    let mut mem_total: u64 = 0;
    let mut mem_available: u64 = 0;
    for line in content.lines() {
        if line.starts_with("MemTotal:") {
            mem_total = line
                .split_whitespace()
                .nth(1)
                .unwrap_or("0")
                .parse()
                .unwrap_or(0);
        } else if line.starts_with("MemAvailable:") {
            mem_available = line
                .split_whitespace()
                .nth(1)
                .unwrap_or("0")
                .parse()
                .unwrap_or(0);
        }
    }
    if mem_total == 0 {
        return Ok(0.0);
    }
    Ok(1.0 - (mem_available as f64 / mem_total as f64) as f32)
}

async fn read_system_metrics(
    snapshot: Arc<SystemSnapshot>,
    cp: Arc<ConnectionPool>,
) -> SystemMetrics {
    let (cpu_load, memory_usage) = *snapshot.metrics.lock().await;
    SystemMetrics {
        cpu_load,
        memory_usage,
        current_connections: cp.active_connections().await,
        max_connections: cp.max_connections().await,
        gpu_metrics: Vec::new(),
    }
}

async fn load_tunnel_key() -> Result<[u8; 32]> {
    let val: Option<String> =
        tokio::task::spawn_blocking(|| std::env::var("HYDRAVPN_TUNNEL_KEY").ok())
            .await
            .unwrap_or(None);
    match val {
        Some(val) => {
            let bytes: Vec<u8> = val.into_bytes();
            if bytes.len() != 32 {
                return Err(anyhow::anyhow!(
                    "HYDRAVPN_TUNNEL_KEY must be 32 bytes, got {}",
                    bytes.len()
                ));
            }
            let mut key: [u8; 32] = [0; 32];
            key.copy_from_slice(&bytes);
            Ok(key)
        }
        None => Err(anyhow::anyhow!(
            "HYDRAVPN_TUNNEL_KEY environment variable not set — refusing to start without tunnel key"
        )),
    }
}

async fn handle_tunnel_connection(
    mut stream: TcpStream,
    cipher: Arc<Aes256Gcm>,
    inbound_tracker: Arc<NonceTracker>,
    outbound_tracker: Arc<NonceTracker>,
    auth_token: [u8; 16],
) -> Result<()> {
    let (mut reader, mut writer) = stream.split();
    let mut len_buf: [u8; 4] = [0u8; 4];
    let mut nonce_buf: [u8; 12] = [0u8; 12];
    let mut packet_count: usize = 0;
    let mut total_bytes_in: usize = 0;
    let mut total_bytes_out: usize = 0;
    let mut authenticated: bool = false;
    let conn_start = Instant::now();
    loop {
        if conn_start.elapsed() > Duration::from_secs(3600) {
            tracing::warn!("Tunnel connection lifetime exceeded (1h), closing");
            break;
        }
        if packet_count >= MAX_PACKETS_PER_CONNECTION {
            tracing::warn!(
                "Tunnel packet rate limit exceeded ({} packets)",
                packet_count
            );
            break;
        }
        packet_count += 1;
        match tokio::time::timeout(
            Duration::from_secs(TUNNEL_READ_TIMEOUT_SECS),
            reader.read_exact(&mut len_buf),
        )
        .await
        {
            Ok(Err(e)) => {
                tracing::warn!("Tunnel read error: {}", e);
                break;
            }
            Err(_) => {
                tracing::warn!("Tunnel read timeout");
                break;
            }
            Ok(Ok(_)) => {}
        }
        let ct_len: usize = u32::from_be_bytes(len_buf) as usize;
        if ct_len < 16 || ct_len > 65535 {
            tracing::warn!("Tunnel invalid ciphertext length: {}", ct_len);
            break;
        }
        match tokio::time::timeout(
            Duration::from_secs(TUNNEL_READ_TIMEOUT_SECS),
            reader.read_exact(&mut nonce_buf),
        )
        .await
        {
            Ok(Err(e)) => {
                tracing::warn!("Tunnel read error: {}", e);
                break;
            }
            Err(_) => {
                tracing::warn!("Tunnel read timeout");
                break;
            }
            Ok(Ok(_)) => {}
        }
        let nonce: aes_gcm::aes::cipher::Array<
            u8,
            aes_gcm::aes::cipher::typenum::UInt<
                aes_gcm::aes::cipher::typenum::UInt<
                    aes_gcm::aes::cipher::typenum::UInt<
                        aes_gcm::aes::cipher::typenum::UInt<
                            aes_gcm::aes::cipher::typenum::UTerm,
                            chacha20poly1305::consts::B1,
                        >,
                        chacha20poly1305::consts::B1,
                    >,
                    chacha20poly1305::consts::B0,
                >,
                chacha20poly1305::consts::B0,
            >,
        > = Nonce::try_from(&nonce_buf[..]).map_err(|e| anyhow::anyhow!("Invalid nonce: {}", e))?;
        let nonce_arr: [u8; 12] = nonce.into();
        if !inbound_tracker.claim(&nonce_arr).await {
            tracing::warn!("Tunnel replayed nonce detected, dropping connection");
            break;
        }
        let mut ct_buf: Vec<u8> = vec![0u8; ct_len];
        match tokio::time::timeout(
            Duration::from_secs(TUNNEL_READ_TIMEOUT_SECS),
            reader.read_exact(&mut ct_buf),
        )
        .await
        {
            Ok(Err(e)) => {
                tracing::warn!("Tunnel read error: {}", e);
                break;
            }
            Err(_) => {
                tracing::warn!("Tunnel read timeout");
                break;
            }
            Ok(Ok(_)) => {}
        }
        total_bytes_in = total_bytes_in.saturating_add(ct_len + 12 + 4);
        if total_bytes_in > MAX_TOTAL_BYTES_PER_CONNECTION {
            tracing::warn!(
                "Tunnel total bytes in limit exceeded ({} bytes)",
                total_bytes_in
            );
            break;
        }
        let pt: Vec<u8> = match cipher.decrypt(&nonce, Payload::from(ct_buf.as_slice())) {
            Ok(pt) => pt,
            Err(e) => {
                tracing::warn!("Tunnel decrypt failed: {}", e);
                break;
            }
        };
        if !authenticated {
            if pt.len() < auth_token.len() || &pt[..auth_token.len()] != auth_token {
                tracing::warn!("Tunnel client authentication failed: invalid auth token");
                break;
            }
            authenticated = true;
            tracing::info!("Tunnel client authenticated");
            let mut resp_nonce_bytes: [u8; 12] = [0u8; 12];
            SysRng
                .try_fill_bytes(&mut resp_nonce_bytes)
                .map_err(|e: rand::rngs::SysError| anyhow::anyhow!("RNG failed: {}", e))?;
            let resp_nonce: aes_gcm::aes::cipher::Array<
                u8,
                aes_gcm::aes::cipher::typenum::UInt<
                    aes_gcm::aes::cipher::typenum::UInt<
                        aes_gcm::aes::cipher::typenum::UInt<
                            aes_gcm::aes::cipher::typenum::UInt<
                                aes_gcm::aes::cipher::typenum::UTerm,
                                chacha20poly1305::consts::B1,
                            >,
                            chacha20poly1305::consts::B1,
                        >,
                        chacha20poly1305::consts::B0,
                    >,
                    chacha20poly1305::consts::B0,
                >,
            > = Nonce::try_from(&resp_nonce_bytes[..]).map_err(
                |e: std::array::TryFromSliceError| anyhow::anyhow!("Invalid nonce: {}", e),
            )?;
            if !outbound_tracker.claim(&resp_nonce_bytes).await {
                tracing::warn!("Tunnel auth nonce already used");
                break;
            }
            let resp_ct: Vec<u8> =
                match cipher.encrypt(&resp_nonce, Payload::from(b"OK".as_slice())) {
                    Ok(resp_ct) => resp_ct,
                    Err(e) => {
                        tracing::warn!("Tunnel auth encrypt failed: {}", e);
                        break;
                    }
                };
            total_bytes_out = total_bytes_out.saturating_add(resp_ct.len() + 12 + 4);
            if total_bytes_out > MAX_TOTAL_BYTES_PER_CONNECTION {
                tracing::warn!(
                    "Tunnel total bytes out limit exceeded ({} bytes)",
                    total_bytes_out
                );
                break;
            }
            let resp_len: [u8; 4] = (resp_ct.len() as u32).to_be_bytes();
            writer.write_all(&resp_len).await?;
            writer.write_all(resp_nonce.as_slice()).await?;
            writer.write_all(&resp_ct).await?;
            continue;
        }
        let mut resp_nonce_bytes: [u8; 12] = [0u8; 12];
        SysRng
            .try_fill_bytes(&mut resp_nonce_bytes)
            .map_err(|e: rand::rngs::SysError| anyhow::anyhow!("RNG failed: {}", e))?;
        let resp_nonce: aes_gcm::aes::cipher::Array<
            u8,
            aes_gcm::aes::cipher::typenum::UInt<
                aes_gcm::aes::cipher::typenum::UInt<
                    aes_gcm::aes::cipher::typenum::UInt<
                        aes_gcm::aes::cipher::typenum::UInt<
                            aes_gcm::aes::cipher::typenum::UTerm,
                            chacha20poly1305::consts::B1,
                        >,
                        chacha20poly1305::consts::B1,
                    >,
                    chacha20poly1305::consts::B0,
                >,
                chacha20poly1305::consts::B0,
            >,
        > = Nonce::try_from(&resp_nonce_bytes[..])
            .map_err(|e: std::array::TryFromSliceError| anyhow::anyhow!("Invalid nonce: {}", e))?;
        if !outbound_tracker.claim(&resp_nonce_bytes).await {
            tracing::warn!("Tunnel replayed outbound nonce detected, dropping connection");
            break;
        }
        let resp_ct: Vec<u8> = match cipher.encrypt(&resp_nonce, Payload::from(pt.as_slice())) {
            Ok(resp_ct) => resp_ct,
            Err(e) => {
                tracing::warn!("Tunnel encrypt failed: {}", e);
                break;
            }
        };
        total_bytes_out = total_bytes_out.saturating_add(resp_ct.len() + 12 + 4);
        if total_bytes_out > MAX_TOTAL_BYTES_PER_CONNECTION {
            tracing::warn!(
                "Tunnel total bytes out limit exceeded ({} bytes)",
                total_bytes_out
            );
            break;
        }
        let resp_len: [u8; 4] = (resp_ct.len() as u32).to_be_bytes();
        writer.write_all(&resp_len).await?;
        writer.write_all(resp_nonce.as_slice()).await?;
        writer.write_all(&resp_ct).await?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .with_thread_ids(true)
        .with_file(true)
        .with_line_number(true)
        .with_env_filter("hydravpn=info,warn")
        .init();

    tracing::info!("🐍 HydraVPN v1.0 - Auto-Healing VPN System");
    tracing::info!("🚀 Initializing with 25K connections support...");
    let config: HydraConfig = match HydraConfig::load("config.toml").await {
        Ok(cfg) => {
            tracing::info!("✅ Configuration loaded from config.toml");
            cfg
        }
        Err(e) => {
            tracing::warn!("⚠️ Failed to load config: {}, using defaults", e);
            HydraConfig::default()
        }
    };
    tracing::info!(
        "   • Max connections: {}",
        config.performance.max_connections
    );
    tracing::info!("   • API port: {}", config.api.port);
    tracing::info!(
        "   • Relocation: {} nodes/min",
        config.relocation.max_per_minute
    );
    let metrics: Arc<MetricsCollector> = Arc::new(MetricsCollector::new().await);
    tracing::info!("✅ Metrics collector initialized");
    let db: Arc<Database> = Arc::new(
        Database::new("data/hydravpn.db")
            .await
            .expect("Failed to initialize database"),
    );
    tracing::info!("✅ Database initialized");
    let connection_pool: Arc<ConnectionPool> = Arc::new(
        ConnectionPool::new(config.performance.max_connections)
            .await
            .expect("Failed to create connection pool"),
    );
    tracing::info!("✅ Connection pool initialized");
    let backpressure: Arc<BackpressureManager> = BackpressureManager::spawn_with_provider(
        BackpressureConfig::default(),
        Arc::new(NoopGpuTelemetry),
        Duration::from_secs(5),
    )
    .await
    .expect("Failed to create backpressure manager");
    tracing::info!("✅ Backpressure manager initialized");
    let scaler: Arc<NodeScaler> = Arc::new(NodeScaler::new(1000, 1, 100).expect("Failed to create node scaler"));
    tracing::info!("✅ Node scaler initialized");
    let watcher: Arc<NodeWatcher> = {
        let node_gen: Arc<NodeGenerator> = Arc::new(NodeGenerator::new());
        Arc::new(NodeWatcher::new(node_gen))
    };
    tracing::info!("✅ Node watcher initialized");
    let rate_limiter: Arc<RateLimiter> =
        Arc::new(RateLimiter::new(config.security.rate_limit).await.expect("Failed to create rate limiter"));
    tracing::info!("✅ Rate limiter initialized");
    let notifier: Arc<WebSocketNotifier> = Arc::new(WebSocketNotifier::new().await);
    tracing::info!("✅ WebSocket notifier initialized");
    let pool: Arc<NodePool> = Arc::new(NodePool::new().await);
    let node_count: usize = pool.get_all_nodes().await.len();
    tracing::info!("✅ Node pool initialized with {} nodes", node_count);
    let relocation_config: hydravpn::relocation::RelocationConfig =
        hydravpn::relocation::RelocationConfig {
            max_relocations_per_minute: config.relocation.max_per_minute,
            min_lifetime_seconds: config.relocation.min_lifetime,
            kill_threshold: config.relocation.kill_threshold,
            relocation_cooldown: Duration::from_secs(config.relocation.cooldown),
            max_attempts: config.relocation.max_attempts,
            max_connections_per_target: 100,
        };
    let relocation_manager: Arc<RelocationManager> =
        Arc::new(RelocationManager::new(relocation_config.clone()).await?);
    relocation_manager.init_metrics().await?;
    tracing::info!("✅ Relocation manager initialized");
    let _kill_threshold_config: u32 = relocation_config.kill_threshold;
    let proxy_config: hydravpn::proxy::manager::ProxyConfig =
        hydravpn::proxy::manager::ProxyConfig {
            max_connections: config.performance.max_connections,
            max_proxies: config.performance.max_proxies,
            connection_timeout: Duration::from_secs(config.performance.connection_timeout),
            keep_alive: Duration::from_secs(config.performance.keep_alive),
            tcp_nodelay: config.performance.tcp_nodelay,
            tcp_fastopen: config.performance.tcp_fastopen,
            backlog: config.performance.backlog,
        };
    let proxy_manager: Arc<ProxyManager> =
        Arc::new(ProxyManager::new(proxy_config, Arc::clone(&db)).await);
    proxy_manager.initialize().await?;
    tracing::info!("✅ Proxy manager initialized");
    let registry: Arc<ProtocolRegistry> = proxy_manager.protocol_registry().await;
    let meter: Arc<TrafficMeter> = registry.meter().await;
    let vless: Arc<VlessHandler> =
        Arc::new(VlessHandler::new(config.performance.max_connections, meter.clone()).await);
    registry.register(vless).await;
    let ss: Arc<ShadowsocksHandler> = Arc::new(ShadowsocksHandler::new(meter.clone()).await);
    registry.register(ss).await;
    let trojan: Arc<TrojanHandler> = Arc::new(TrojanHandler::new(meter.clone()).await);
    registry.register(trojan).await;
    register_wireguard(&registry, &meter, &config.wireguard).await?;
    let hy2: Arc<Hysteria2Handler> = Arc::new(Hysteria2Handler::new(meter.clone()).await);
    registry.register(hy2).await;

    tracing::info!("✅ Protocols registered: {:?}", registry.protocols().await);
    for node in pool.get_all_nodes().await {
        let _ = relocation_manager.add_node(node, None).await;
    }
    let mobile_state: Arc<MobileState> = Arc::new(MobileState::new().await);
    let app: axum::Router = create_routes(
        pool.clone(),
        relocation_manager.clone(),
        proxy_manager.clone(),
        mobile_state.clone(),
    )
    .await;
    let addr: String = format!("0.0.0.0:{}", config.api.port);
    let listener: TcpListener = TcpListener::bind(&addr).await?;
    tracing::info!("📡 API Server running on http://{}", addr);
    let shutdown_flag: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let mut background_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    proxy_manager
        .start_background_tasks(shutdown_flag.clone())
        .await;
    let rate_limiter_cleanup: Arc<RateLimiter> = rate_limiter.clone();
    let (rate_limiter_shutdown_tx, rate_limiter_shutdown_rx) = tokio::sync::watch::channel(false);
    let rate_limiter_task: tokio::task::JoinHandle<()> =
        rate_limiter_cleanup.spawn_cleanup_task(rate_limiter_shutdown_rx).await;
    background_tasks.push(rate_limiter_task);
    let pool_clone: Arc<NodePool> = pool.clone();
    let relocation_clone: Arc<RelocationManager> = relocation_manager.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    let health_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Health check task stopping...");
                break;
            }
            interval.tick().await;
            let nodes: Vec<hydravpn::db::Node> = pool_clone.get_all_nodes().await;
            let mut healthy: usize = 0;
            let mut dead: usize = 0;
            for node in nodes {
                let addr: String = format!("{}:{}", node.address, node.port);
                let is_alive: bool = matches!(
                    tokio::time::timeout(
                        Duration::from_secs(3),
                        tokio::net::TcpStream::connect(&addr)
                    )
                    .await,
                    Ok(Ok(_))
                );
                if is_alive {
                    healthy += 1;
                } else {
                    dead += 1;
                    tracing::warn!("⚠️ Node {} is dead", node.id);

                    if let Err(e) = relocation_clone.mark_dead(node.id).await {
                        tracing::error!("❌ Failed to mark node {} dead: {}", node.id, e);
                    }
                    relocation_clone.record_kill().await;

                    if let Err(e) = relocation_clone
                        .relocate_node(
                            node.id,
                            hydravpn::relocation::RelocationReason::KillDetected,
                            None,
                            None,
                        )
                        .await
                    {
                        tracing::error!("❌ Relocation failed: {}", e);
                    }
                }
            }
            if healthy > 0 && dead > 0 {
                tracing::info!("📊 Health: {} alive, {} dead", healthy, dead);
            }
            if let Some(last_event) = relocation_clone.get_last_event().await {
                tracing::debug!(
                    "📋 Last relocation: {} reason={:?} old={}:{}",
                    last_event.node_id,
                    last_event.reason,
                    last_event.old_location.address,
                    last_event.old_location.port
                );
            }
        }
    });
    background_tasks.push(health_handle);
    tracing::info!("✅ Health check task started");
    let relocation_clone: Arc<RelocationManager> = relocation_manager.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    let relocation_for_task: Arc<RelocationManager> = relocation_clone.clone();
    let relocation_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Auto-relocation task stopping...");
                break;
            }
            interval.tick().await;
            match relocation_for_task.detect_and_relocate().await {
                Ok(events) => {
                    if !events.is_empty() {
                        tracing::info!("🔄 {} nodes relocated", events.len());
                        for event in events {
                            tracing::debug!(
                                "   • {} → {}:{} ({}ms)",
                                event.node_id,
                                event.new_location.address,
                                event.new_location.port,
                                event.duration_ms
                            );
                        }
                    }
                }
                Err(e) => {
                    tracing::error!("❌ Relocation detection error: {}", e);
                }
            }
        }
    });
    background_tasks.push(relocation_handle);
    tracing::info!("✅ Auto-relocation task started");
    let pool_clone: Arc<NodePool> = pool.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    let rotation_relocation: Arc<RelocationManager> = relocation_manager.clone();
    rotation_relocation.start_watcher().await;
    let rotation_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(300));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Scheduled rotation task stopping...");
                break;
            }
            interval.tick().await;
            let nodes: Vec<hydravpn::db::Node> = pool_clone.get_all_nodes().await;
            let rotate_count: usize = ((nodes.len() as f32) * 0.1).max(1.0) as usize;
            if !nodes.is_empty() {
                tracing::info!("🔄 Rotating {} nodes...", rotate_count.min(nodes.len()));
                for node in nodes.iter().take(rotate_count.min(nodes.len())) {
                    if node.node_type == "decoy" || node.kill_count > 0 {
                        tracing::debug!("🔄 Rotating node {}", node.id);
                        let reason: hydravpn::relocation::RelocationReason = if node.kill_count > 0
                        {
                            hydravpn::relocation::RelocationReason::Performance
                        } else if node.node_type == "decoy" {
                            hydravpn::relocation::RelocationReason::Overload
                        } else {
                            hydravpn::relocation::RelocationReason::Rotation
                        };
                        if let Err(e) = rotation_relocation
                            .relocate_node(node.id, reason, None, None)
                            .await
                        {
                            tracing::error!("❌ Rotation failed for node {}: {}", node.id, e);
                        }
                    }
                }
            }
        }
    });
    background_tasks.push(rotation_handle);
    tracing::info!("✅ Scheduled rotation task started");
    let pool_clone: Arc<NodePool> = pool.clone();
    let proxy_clone: Arc<ProxyManager> = proxy_manager.clone();
    let metrics_clone: Arc<MetricsCollector> = metrics.clone();
    let watcher_clone: Arc<NodeWatcher> = watcher.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    let metrics_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(10));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Metrics collection task stopping...");
                break;
            }
            interval.tick().await;
            let nodes: Vec<hydravpn::db::Node> = pool_clone.get_all_nodes().await;
            let stats: hydravpn::proxy::manager::ProxyStats = proxy_clone.get_stats().await;
            metrics_clone
                .set_connections(stats.active_connections as usize)
                .await;
            metrics_clone.record_traffic(stats.total_bytes, 0).await;
            let real_count: usize = nodes
                .iter()
                .filter(|n: &&hydravpn::db::Node| n.node_type == "real")
                .count();
            let decoy_count: usize = nodes
                .iter()
                .filter(|n: &&hydravpn::db::Node| n.node_type == "decoy")
                .count();
            metrics_clone.update_nodes(real_count, decoy_count).await;
            relocation_clone
                .update_active_nodes(real_count as u32)
                .await;
            relocation_clone.update_pending_relocations(0).await;
            let _kt: Option<u32> = relocation_clone.node_kill_threshold(Uuid::nil()).await;
            let _last_event = relocation_clone.get_last_event().await;

            tracing::debug!(
                "📊 Nodes: {} | Connections: {}/{} | Proxies: {} | Real: {} | Decoy: {} | KillThreshold: {}",
                nodes.len(),
                stats.active_connections,
                stats.max_connections,
                stats.total_proxies,
                real_count,
                decoy_count,
                watcher_clone.kill_threshold()
            );
        }
    });
    background_tasks.push(metrics_handle);
    tracing::info!("✅ Metrics collection task started");
    let pool_clone: Arc<NodePool> = pool.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    let cleanup_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(600));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Node cleanup task stopping...");
                break;
            }

            interval.tick().await;

            let nodes: Vec<hydravpn::db::Node> = pool_clone.get_all_nodes().await;
            let now: time::OffsetDateTime = time::OffsetDateTime::now_utc();
            let mut removed: i32 = 0;

            for node in nodes {
                let age: time::Duration = now - node.created_at;
                if age.whole_hours() > 24 && node.kill_count > 1 {
                    tracing::info!("🗑️ Removing old node {}", node.id);
                    pool_clone.remove_node(node.id).await;
                    removed += 1;
                }
            }

            if removed > 0 {
                tracing::info!("🗑️ Removed {} old nodes", removed);
            }
        }
    });
    background_tasks.push(cleanup_handle);
    tracing::info!("✅ Node cleanup task started");

    let pool_clone: Arc<NodePool> = pool.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    let scaler_clone: Arc<NodeScaler> = scaler.clone();
    let proxy_shutdown_clone: Arc<ProxyManager> = proxy_manager.clone();

    let pool_for_task: Arc<NodePool> = pool_clone.clone();
    let rebalance_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(120));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Rebalance task stopping...");
                break;
            }

            interval.tick().await;

            let _nodes: Vec<hydravpn::db::Node> = pool_for_task.get_all_nodes().await;
            let proxy_stats = proxy_manager.get_stats().await;
            let total_connections: u32 = proxy_stats.total_connections as u32;
            let required: u32 = scaler_clone
                .calculate_required_nodes(total_connections);

            if let Err(e) = pool_for_task.rebalance().await {
                tracing::error!("❌ Rebalance error: {}", e);
            }

            tracing::debug!("📈 Scaler: required nodes: {}", required);
        }
    });
    background_tasks.push(rebalance_handle);
    tracing::info!("✅ Pool rebalance task started");

    let pool_clone: Arc<NodePool> = pool.clone();
    let proxy_clone: Arc<ProxyManager> = proxy_shutdown_clone.clone();
    let relocation_clone: Arc<RelocationManager> = relocation_manager.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    let rate_limiter_shutdown_tx_clone = rate_limiter_shutdown_tx.clone();

    let shutdown_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        match signal::ctrl_c().await {
            Ok(()) => {
                tracing::info!("🛑 Received shutdown signal, gracefully stopping...");
            }
            Err(e) => {
                tracing::error!("❌ Failed to listen for shutdown signal: {}", e);
                return;
            }
        }
        shutdown_flag_clone.store(true, Ordering::SeqCst);
        let _ = rate_limiter_shutdown_tx_clone.send(true);
        let start: std::time::Instant = std::time::Instant::now();
        tracing::info!("🚫 Stopping accepting new connections...");
        let active: u32 = proxy_clone.get_stats().await.active_connections;
        if active > 0 {
            tracing::info!("⏳ Waiting for {} active connections to finish...", active);
            let timeout: tokio::time::Sleep = tokio::time::sleep(Duration::from_secs(30));
            tokio::pin!(timeout);
            let mut last_count: u32 = active;
            loop {
                tokio::select! {
                    _ = &mut timeout => {
                        tracing::warn!("⏰ Timeout waiting for connections, forcing shutdown");
                        break;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {
                        let current = proxy_clone.get_stats().await.active_connections;
                        if current == 0 {
                            tracing::info!("✅ All connections closed");
                            break;
                        }
                        if current != last_count {
                            tracing::debug!("   • Active connections remaining: {}", current);
                            last_count = current;
                        }
                    }
                }
            }
        }

        tracing::info!("🛑 Shutting down proxy manager...");
        if let Err(e) = proxy_clone.shutdown().await {
            tracing::error!("❌ Proxy shutdown error: {}", e);
        }

        tracing::info!("🛑 Shutting down relocation manager...");
        relocation_clone.shutdown().await;

        tracing::info!("💾 Saving state...");
        let _ = pool_clone.save_state().await;
        let nodes: Vec<hydravpn::db::Node> = pool_clone.get_all_nodes().await;
        for node in &nodes {
            if let Err(e) = db.save_node(node).await {
                tracing::warn!("⚠️ Failed to save node {} to DB: {}", node.id, e);
            }
        }
        let _ = db.get_stats().await;

        let elapsed = start.elapsed();
        tracing::info!(
            "✅ HydraVPN stopped successfully in {:.2}s",
            elapsed.as_secs_f32()
        );
    });

    tracing::info!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    tracing::info!("🌐 HydraVPN is now running with:");
    tracing::info!(
        "   • {} max connections",
        config.performance.max_connections
    );
    tracing::info!("   • Auto-relocation on kill detection");
    tracing::info!("   • 5:1 decoy ratio");
    tracing::info!("   • Auto-scaling nodes");
    tracing::info!("   • Health checks every 30s");
    tracing::info!("   • Prometheus metrics at /metrics");
    tracing::info!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");

    let server: axum::serve::Serve<TcpListener, axum::Router, axum::Router> =
        axum::serve(listener, app);
    let tunnel_addr: String = format!("0.0.0.0:{}", config.api.port + 1);
    let system_snapshot: Arc<SystemSnapshot> = SystemSnapshot::new();
    let snapshot_update: Arc<SystemSnapshot> = system_snapshot.clone();
    let snapshot_shutdown: Arc<AtomicBool> = shutdown_flag.clone();
    let snapshot_task: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        snapshot_update.update_periodically(snapshot_shutdown).await;
    });
    background_tasks.push(snapshot_task);
    let (tunnel_shutdown_tx, _) = mpsc::channel::<()>(1);
    let tunnel_key = load_tunnel_key().await?;
    let tunnel_cipher: Arc<
        aes_gcm::AesGcm<
            aes_gcm::aes::Aes256,
            aes_gcm::aes::cipher::typenum::UInt<
                aes_gcm::aes::cipher::typenum::UInt<
                    aes_gcm::aes::cipher::typenum::UInt<
                        aes_gcm::aes::cipher::typenum::UInt<
                            aes_gcm::aes::cipher::typenum::UTerm,
                            chacha20poly1305::consts::B1,
                        >,
                        chacha20poly1305::consts::B1,
                    >,
                    chacha20poly1305::consts::B0,
                >,
                chacha20poly1305::consts::B0,
            >,
        >,
    > = Arc::new(Aes256Gcm::new_from_slice(&tunnel_key).expect("Invalid tunnel key length"));
    let inbound_tracker: Arc<NonceTracker> = NonceTracker::new();
    let outbound_tracker: Arc<NonceTracker> = NonceTracker::new();
    let auth_token: [u8; 16] = *TUNNEL_AUTH_TOKEN;
    let tunnel_semaphore: Arc<Semaphore> =
        Arc::new(Semaphore::new(config.performance.max_connections));
    let tunnel_backpressure: Arc<BackpressureManager> = backpressure.clone();
    let tunnel_connection_pool: Arc<ConnectionPool> = connection_pool.clone();
    let tunnel_rate_limiter: Arc<RateLimiter> = rate_limiter.clone();
    let tunnel_notifier: Arc<WebSocketNotifier> = notifier.clone();
    let tunnel_shutdown_flag: Arc<AtomicBool> = shutdown_flag.clone();
    let tunnel_conn_handles: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>> =
        Arc::new(Mutex::new(Vec::new()));
    let tunnel_conn_handles_cleanup: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>> =
        Arc::clone(&tunnel_conn_handles);
    let tunnel_conn_handles_for_shutdown: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>> =
        Arc::clone(&tunnel_conn_handles);
    let cleanup_task: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut handles = tunnel_conn_handles_cleanup.lock().await;
            handles.retain(|h| !h.is_finished());
        }
    });
    background_tasks.push(cleanup_task);
    let retain_inbound: Arc<NonceTracker> = Arc::clone(&inbound_tracker);
    let retain_outbound: Arc<NonceTracker> = Arc::clone(&outbound_tracker);
    let retain_task: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        loop {
            interval.tick().await;
            let now = Instant::now();
            retain_inbound
                .used
                .retain(|_, &mut time| now.duration_since(time) <= Duration::from_secs(300));
            retain_outbound
                .used
                .retain(|_, &mut time| now.duration_since(time) <= Duration::from_secs(300));
        }
    });
    background_tasks.push(retain_task);
    let tunnel_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        let listener: TcpListener = match TcpListener::bind(&tunnel_addr).await {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("Failed to bind tunnel listener on {}: {}", tunnel_addr, e);
                return;
            }
        };
        tracing::info!("Tunnel listener on {}", tunnel_addr);
        let snapshot: Arc<SystemSnapshot> = system_snapshot.clone();
        loop {
            if tunnel_shutdown_flag.load(Ordering::SeqCst) {
                tracing::info!("🛑 Tunnel listener stopping...");
                break;
            }
            match tokio::time::timeout(Duration::from_millis(200), listener.accept()).await {
                Ok(Ok((stream, addr))) => {
                    let cipher: Arc<
                        aes_gcm::AesGcm<
                            aes_gcm::aes::Aes256,
                            aes_gcm::aes::cipher::typenum::UInt<
                                aes_gcm::aes::cipher::typenum::UInt<
                                    aes_gcm::aes::cipher::typenum::UInt<
                                        aes_gcm::aes::cipher::typenum::UInt<
                                            aes_gcm::aes::cipher::typenum::UTerm,
                                            chacha20poly1305::consts::B1,
                                        >,
                                        chacha20poly1305::consts::B1,
                                    >,
                                    chacha20poly1305::consts::B0,
                                >,
                                chacha20poly1305::consts::B0,
                            >,
                        >,
                    > = Arc::clone(&tunnel_cipher);
                    let bp: Arc<BackpressureManager> = Arc::clone(&tunnel_backpressure);
                    let cp: Arc<ConnectionPool> = Arc::clone(&tunnel_connection_pool);
                    let rl: Arc<RateLimiter> = Arc::clone(&tunnel_rate_limiter);
                    let nf: Arc<WebSocketNotifier> = Arc::clone(&tunnel_notifier);
                    let client_ip: String = addr.ip().to_string();
                    let sem_permit: tokio::sync::OwnedSemaphorePermit = match tokio::time::timeout(
                        Duration::from_secs(5),
                        tunnel_semaphore.clone().acquire_owned(),
                    )
                    .await
                    {
                        Ok(Ok(p)) => p,
                        Ok(Err(e)) => {
                            tracing::error!("Tunnel semaphore error: {}", e);
                            continue;
                        }
                        Err(_) => {
                            tracing::warn!(
                                "Tunnel semaphore acquire timeout, rejecting connection"
                            );
                            continue;
                        }
                    };
                    let cp_permit: hydravpn::connection::pool::PooledConnection =
                        match cp.acquire().await {
                            Ok(p) => p,
                            Err(e) => {
                                tracing::warn!("Connection pool full, rejecting connection: {}", e);
                                drop(sem_permit);
                                continue;
                            }
                        };

                    let it: Arc<NonceTracker> = Arc::clone(&inbound_tracker);
                    let ot: Arc<NonceTracker> = Arc::clone(&outbound_tracker);
                    let at: [u8; 16] = auth_token;
                    let snapshot_clone = snapshot.clone();
                    let tch_clone = tunnel_conn_handles.clone();

                    let tch_inner = tch_clone.clone();
                    let outer_handle = tokio::spawn(async move {
                        let metrics: SystemMetrics = read_system_metrics(snapshot_clone, cp).await;
                        let (decision, _guard) = bp.evaluate(&metrics).await;
                        match decision.connection {
                            ConnectionAction::Reject { reason, .. } => {
                                tracing::warn!(
                                    "🚫 Tunnel connection rejected from {}: {}",
                                    client_ip,
                                    reason
                                );
                                let _ = nf.notify_status("rejected", &reason).await;
                                return;
                            }
                            ConnectionAction::Throttle { delay } => {
                                tokio::time::sleep(delay).await;
                            }
                            ConnectionAction::Accept => {}
                        }

                        if let Err(e) = rl.check_limit(&client_ip).await {
                            tracing::warn!("🚫 Rate limit exceeded for {}: {}", client_ip, e);
                            return;
                        }

                        let inner_handle = tokio::spawn(async move {
                            let _sem_permit: tokio::sync::OwnedSemaphorePermit = sem_permit;
                            let _cp_permit: hydravpn::connection::pool::PooledConnection =
                                cp_permit;
                            if let Err(e) =
                                handle_tunnel_connection(stream, cipher, it, ot, at).await
                            {
                                tracing::warn!("Tunnel connection error: {}", e);
                            }
                        });
                        tch_inner.lock().await.push(inner_handle);
                    });
                    tch_clone.lock().await.push(outer_handle);
                }
                Ok(Err(e)) => tracing::error!("Tunnel accept error: {}", e),
                Err(_) => continue,
            }
        }
    });
    let proxy_handles: Vec<tokio::task::JoinHandle<()>> = vec![
        tokio::spawn({
            let pm: Arc<ProxyManager> = Arc::clone(&proxy_shutdown_clone);
            async move {
                let addr: String = format!("0.0.0.0:{}", config.api.port + 2);
                if let Err(e) = pm.serve(&addr, "vless").await {
                    tracing::error!("❌ VLESS proxy listener error: {}", e);
                }
            }
        }),
        tokio::spawn({
            let pm: Arc<ProxyManager> = Arc::clone(&proxy_shutdown_clone);
            async move {
                let addr: String = format!("0.0.0.0:{}", config.api.port + 3);
                if let Err(e) = pm.serve(&addr, "shadowsocks").await {
                    tracing::error!("❌ Shadowsocks proxy listener error: {}", e);
                }
            }
        }),
        tokio::spawn({
            let pm: Arc<ProxyManager> = Arc::clone(&proxy_shutdown_clone);
            async move {
                let addr: String = format!("0.0.0.0:{}", config.api.port + 4);
                if let Err(e) = pm.serve(&addr, "trojan").await {
                    tracing::error!("❌ Trojan proxy listener error: {}", e);
                }
            }
        }),
        tokio::spawn({
            let pm: Arc<ProxyManager> = Arc::clone(&proxy_shutdown_clone);
            async move {
                let addr: String = format!("0.0.0.0:{}", config.api.port + 5);
                if let Err(e) = pm.serve(&addr, "wireguard").await {
                    tracing::error!("❌ WireGuard proxy listener error: {}", e);
                }
            }
        }),
        tokio::spawn({
            let pm: Arc<ProxyManager> = Arc::clone(&proxy_shutdown_clone);
            async move {
                let addr: String = format!("0.0.0.0:{}", config.api.port + 6);
                if let Err(e) = pm.serve(&addr, "hysteria2").await {
                    tracing::error!("❌ Hysteria2 proxy listener error: {}", e);
                }
            }
        }),
    ];
    tokio::select! {
        result = server => {
            if let Err(e) = result {
                tracing::error!("❌ Server error: {}", e);
            }
        }
        _ = shutdown_handle => {
            tracing::info!("🛑 Shutdown signal received");
        }
    }

    // Graceful shutdown of tunnel listener
    let _ = tunnel_shutdown_tx.send(()).await;
    let _ = tokio::time::timeout(Duration::from_secs(10), tunnel_handle).await;

    // Graceful shutdown of tunnel connections
    let mut conn_handles = tunnel_conn_handles_for_shutdown.lock().await;
    for handle in conn_handles.drain(..) {
        handle.abort();
    }
    drop(conn_handles);

    for handle in proxy_handles {
        handle.abort();
    }

    tracing::info!("🛑 Waiting for background tasks to finish...");
    for handle in background_tasks {
        let _ = handle.await;
    }
    tracing::info!("✅ All background tasks stopped");

    Ok(())
}
