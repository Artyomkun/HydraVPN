mod api;
mod node;
mod db;
mod connection;
mod proxy;
mod relocation;
mod security;
mod monitoring;
mod config;
mod notifications;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::signal;
use tokio::net::TcpListener;
use tracing_subscriber;
use anyhow::Result;

use crate::node::pool::NodePool;
use crate::relocation::RelocationManager;
use crate::proxy::manager::ProxyManager;
use crate::proxy::protocol::{ProtocolRegistry, TrafficMeter};
use crate::proxy::{
    VlessHandler, ShadowsocksHandler,
    TrojanHandler, WireGuardHandler, Hysteria2Handler,
};
use crate::config::HydraConfig;
use crate::api::create_routes;
use crate::monitoring::dashboard::MetricsCollector;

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
    
    tracing::info!("🐍 HydraVPN v2.0 - Auto-Healing VPN System");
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
    
    tracing::info!("   • Max connections: {}", config.performance.max_connections);
    tracing::info!("   • API port: {}", config.api.port);
    tracing::info!("   • Relocation: {} nodes/min", config.relocation.max_per_minute);

    let _metrics: Arc<MetricsCollector> = Arc::new(MetricsCollector::new());
    tracing::info!("✅ Metrics collector initialized");

    let pool: Arc<NodePool> = Arc::new(NodePool::new().await);
    let node_count: usize = pool.get_all_nodes().await.len();
    
    tracing::info!("✅ Node pool initialized with {} nodes", node_count);

    let relocation_config: relocation::RelocationConfig = relocation::RelocationConfig {
        max_relocations_per_minute: config.relocation.max_per_minute,
        min_lifetime_seconds: config.relocation.min_lifetime,
        kill_threshold: config.relocation.kill_threshold,
        relocation_cooldown: Duration::from_secs(config.relocation.cooldown),
        max_attempts: config.relocation.max_attempts,
        port_range_start: config.relocation.port_range.start,
        port_range_end: config.relocation.port_range.end,
        ws_paths: config.relocation.ws_paths.clone(),
    };
    
    let relocation_manager: Arc<RelocationManager> = Arc::new(RelocationManager::new(relocation_config).await);
    tracing::info!("✅ Relocation manager initialized");

    let proxy_config: proxy::manager::ProxyConfig = proxy::manager::ProxyConfig {
        max_connections: config.performance.max_connections,
        max_proxies: config.performance.max_proxies,
        connection_timeout: Duration::from_secs(config.performance.connection_timeout),
        keep_alive: Duration::from_secs(config.performance.keep_alive),
        tcp_nodelay: config.performance.tcp_nodelay,
        tcp_fastopen: config.performance.tcp_fastopen,
        backlog: config.performance.backlog,
    };
    
    let proxy_manager: Arc<ProxyManager> = Arc::new(ProxyManager::new(proxy_config).await);
    proxy_manager.initialize().await?;
    tracing::info!("✅ Proxy manager initialized");

    let registry: Arc<ProtocolRegistry> = proxy_manager.protocol_registry();
    let meter: Arc<TrafficMeter> = registry.meter();

    let vless: Arc<VlessHandler> = Arc::new(VlessHandler::new(10240, meter.clone()));
    registry.register(vless).await;

    let ss: Arc<ShadowsocksHandler> = Arc::new(ShadowsocksHandler::new(meter.clone()));
    registry.register(ss).await;

    let trojan: Arc<TrojanHandler> = Arc::new(TrojanHandler::new(meter.clone()));
    registry.register(trojan).await;

    let wg: Arc<WireGuardHandler> = Arc::new(WireGuardHandler::new(meter.clone()));
    registry.register(wg).await;

    let hy2: Arc<Hysteria2Handler> = Arc::new(Hysteria2Handler::new(meter.clone()));
    registry.register(hy2).await;

    tracing::info!("✅ Protocols registered: {:?}", registry.protocols().await);

    let app: axum::Router = create_routes(
        pool.clone(),
        relocation_manager.clone(),
        proxy_manager.clone(),
    );
    
    let addr: String = format!("0.0.0.0:{}", config.api.port);
    let listener: TcpListener = TcpListener::bind(&addr).await?;
    tracing::info!("📡 API Server running on http://{}", addr);

    let shutdown_flag: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let pool_clone: Arc<NodePool> = pool.clone();
    let relocation_clone: Arc<RelocationManager> = relocation_manager.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    
    tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Health check task stopping...");
                break;
            }
            
            interval.tick().await;
            
            let nodes: Vec<crate::db::Node> = pool_clone.get_all_nodes().await;
            let mut healthy: usize = 0;
            let mut dead: usize = 0;
            
            for node in nodes {
                let addr: String = format!("{}:{}", node.address, node.port);
                let is_alive: bool = tokio::time::timeout(
                    Duration::from_secs(3),
                    tokio::net::TcpStream::connect(&addr)
                ).await.is_ok();
                
                if is_alive {
                    healthy += 1;
                } else {
                    dead += 1;
                    tracing::warn!("⚠️ Node {} is dead", node.id);
                    
                    if let Err(e) = relocation_clone.relocate_node(
                        node.id, 
                        relocation::RelocationReason::KillDetected
                    ).await {
                        tracing::error!("❌ Relocation failed: {}", e);
                    }
                }
            }
            
            if healthy > 0 && dead > 0 {
                tracing::info!("📊 Health: {} alive, {} dead", healthy, dead);
            }
        }
    });
    tracing::info!("✅ Health check task started");

    let relocation_clone: Arc<RelocationManager> = relocation_manager.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    
    let relocation_for_task: Arc<RelocationManager> = relocation_clone.clone();
    tokio::spawn(async move {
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
    tracing::info!("✅ Auto-relocation task started");

    let pool_clone: Arc<NodePool> = pool.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    
    tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(300));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Scheduled rotation task stopping...");
                break;
            }
            
            interval.tick().await;
            
            let nodes: Vec<crate::db::Node> = pool_clone.get_all_nodes().await;
            let rotate_count: usize = ((nodes.len() as f32) * 0.1).max(1.0) as usize;
            
            if !nodes.is_empty() {
                tracing::info!("🔄 Rotating {} nodes...", rotate_count.min(nodes.len()));
                for node in nodes.iter().take(rotate_count.min(nodes.len())) {
                    if node.node_type == "decoy" || node.kill_count > 0 {
                        tracing::debug!("🔄 Rotating node {}", node.id);
                        pool_clone.regenerate_node(node.id).await;
                    }
                }
            }
        }
    });
    tracing::info!("✅ Scheduled rotation task started");

    let pool_clone: Arc<NodePool> = pool.clone();
    let proxy_clone: Arc<ProxyManager> = proxy_manager.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    
    tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(10));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Metrics collection task stopping...");
                break;
            }
            
            interval.tick().await;
            
            let nodes = pool_clone.get_all_nodes().await;
            let stats = proxy_clone.get_stats().await;
            
            tracing::debug!(
                "📊 Nodes: {} | Connections: {}/{} | Proxies: {}",
                nodes.len(),
                stats.active_connections,
                stats.max_connections,
                stats.total_proxies
            );
        }
    });
    tracing::info!("✅ Metrics collection task started");

    let pool_clone: Arc<NodePool> = pool.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    
    tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(600));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Node cleanup task stopping...");
                break;
            }
            
            interval.tick().await;
            
            let nodes: Vec<crate::db::Node> = pool_clone.get_all_nodes().await;
            let now: chrono::prelude::DateTime<chrono::prelude::Utc> = chrono::Utc::now();
            let mut removed: i32 = 0;
            
            for node in nodes {
                let age: chrono::TimeDelta = now - node.created_at;
                if age.num_hours() > 24 && node.kill_count > 1 {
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
    tracing::info!("✅ Node cleanup task started");

    let pool_clone: Arc<NodePool> = pool.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    
    let pool_for_task: Arc<NodePool> = pool_clone.clone();
    tokio::spawn(async move {
        let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_secs(120));
        loop {
            if shutdown_flag_clone.load(Ordering::SeqCst) {
                tracing::info!("🛑 Rebalance task stopping...");
                break;
            }
            
            interval.tick().await;
            
            if let Err(e) = pool_for_task.rebalance().await {
                tracing::error!("❌ Rebalance error: {}", e);
            }
        }
    });
    tracing::info!("✅ Pool rebalance task started");

    let pool_clone: Arc<NodePool> = pool.clone();
    let proxy_clone: Arc<ProxyManager> = proxy_manager.clone();
    let relocation_clone: Arc<RelocationManager> = relocation_manager.clone();
    let shutdown_flag_clone: Arc<AtomicBool> = shutdown_flag.clone();
    
    let shutdown_handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
        match signal::ctrl_c().await {
            Ok(()) => {
                tracing::info!("🛑 Received shutdown signal, gracefully stopping...");
            }
            Err(e) => {
                tracing::error!("❌ Failed to listen for shutdown signal: {}", e);
                std::process::exit(1);
            }
        }
        
        shutdown_flag_clone.store(true, Ordering::SeqCst);
        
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
        
        let elapsed = start.elapsed();
        tracing::info!("✅ HydraVPN stopped successfully in {:.2}s", elapsed.as_secs_f32());
        std::process::exit(0);
    });

    tracing::info!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    tracing::info!("🌐 HydraVPN is now running with:");
    tracing::info!("   • {} max connections", config.performance.max_connections);
    tracing::info!("   • Auto-relocation on kill detection");
    tracing::info!("   • 5:1 decoy ratio");
    tracing::info!("   • Auto-scaling nodes");
    tracing::info!("   • Health checks every 30s");
    tracing::info!("   • Prometheus metrics at /metrics");
    tracing::info!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    
    let server: axum::serve::Serve<axum::Router, axum::Router> = axum::serve(listener, app);
    
    tokio::select! {
        result = server => {
            if let Err(e) = result {
                tracing::error!("❌ Server error: {}", e);
                return Err(e.into());
            }
        }
        _ = shutdown_handle => {
            tracing::info!("🛑 Shutdown complete");
        }
    }
    
    Ok(())
}