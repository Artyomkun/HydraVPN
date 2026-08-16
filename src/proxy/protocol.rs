use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::pin::Pin;

use anyhow::{Result, anyhow};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::RwLock;
use tracing::{debug, warn};
use futures::future::Future;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProtocolType {
    Vless,
    Shadowsocks,
    Trojan,
    WireGuard,
    Hysteria2,
}

impl ProtocolType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProtocolType::Vless => "vless",
            ProtocolType::Shadowsocks => "shadowsocks",
            ProtocolType::Trojan => "trojan",
            ProtocolType::WireGuard => "wireguard",
            ProtocolType::Hysteria2 => "hysteria2",
        }
    }

    pub fn from_str(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "vless" => Ok(ProtocolType::Vless),
            "shadowsocks" | "ss" => Ok(ProtocolType::Shadowsocks),
            "trojan" => Ok(ProtocolType::Trojan),
            "wireguard" | "wg" => Ok(ProtocolType::WireGuard),
            "hysteria2" | "hy2" => Ok(ProtocolType::Hysteria2),
            _ => Err(anyhow!("Unknown protocol: {}", s)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrafficCounter {
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub started_at: Instant,
    pub last_update: Instant,
}

impl TrafficCounter {
    pub fn new() -> Self {
        let now: Instant = Instant::now();
        Self {
            bytes_in: 0,
            bytes_out: 0,
            started_at: now,
            last_update: now,
        }
    }

    pub fn add_in(&mut self, n: u64) {
        self.bytes_in += n;
        self.last_update = Instant::now();
    }

    pub fn add_out(&mut self, n: u64) {
        self.bytes_out += n;
        self.last_update = Instant::now();
    }

    pub fn total(&self) -> u64 {
        self.bytes_in + self.bytes_out
    }

    pub fn avg_rate(&self) -> f64 {
        let elapsed = self.started_at.elapsed().as_secs_f64();
        if elapsed < 0.001 {
            return 0.0;
        }
        self.total() as f64 / elapsed
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrafficLimits {
    pub quota_bytes: u64,
    pub speed_limit_kbps: u64,
    pub max_connections: usize,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl Default for TrafficLimits {
    fn default() -> Self {
        Self {
            quota_bytes: 0,
            speed_limit_kbps: 0,
            max_connections: 5,
            expires_at: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UserTrafficState {
    pub user_id: String,
    pub protocol: ProtocolType,
    pub limits: TrafficLimits,
    pub used_bytes: u64,
    pub active_connections: usize,
    pub last_reset: Instant,
}

impl UserTrafficState {
    pub fn new(user_id: String, protocol: ProtocolType, limits: TrafficLimits) -> Self {
        Self {
            user_id,
            protocol,
            limits,
            used_bytes: 0,
            active_connections: 0,
            last_reset: Instant::now(),
        }
    }

    pub fn can_connect(&self) -> bool {
        if let Some(expires) = self.limits.expires_at {
            if chrono::Utc::now() > expires {
                return false;
            }
        }

        if self.active_connections >= self.limits.max_connections {
            return false;
        }

        if self.limits.quota_bytes > 0 && self.used_bytes >= self.limits.quota_bytes {
            return false;
        }

        true
    }

    pub fn quota_exceeded(&self) -> bool {
        self.limits.quota_bytes > 0 && self.used_bytes >= self.limits.quota_bytes
    }

    pub fn remaining_bytes(&self) -> u64 {
        if self.limits.quota_bytes == 0 {
            u64::MAX
        } else {
            self.limits.quota_bytes.saturating_sub(self.used_bytes)
        }
    }

    pub fn usage_ratio(&self) -> f64 {
        if self.limits.quota_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.limits.quota_bytes as f64).min(1.0)
        }
    }
}

#[derive(Clone)]
pub struct TrafficMeter {
    states: Arc<RwLock<dashmap::DashMap<(String, ProtocolType), UserTrafficState>>>,
    total_bytes: Arc<RwLock<u64>>,
}

impl TrafficMeter {
    pub fn new() -> Self {
        Self {
            states: Arc::new(RwLock::new(dashmap::DashMap::new())),
            total_bytes: Arc::new(RwLock::new(0)),
        }
    }

    pub async fn register_user(
        &self,
        user_id: String,
        protocol: ProtocolType,
        limits: TrafficLimits,
    ) {
        let state: UserTrafficState = UserTrafficState::new(user_id.clone(), protocol, limits);
        self.states.write().await.insert((user_id.clone(), protocol), state);
        debug!("Registered user {}", user_id);
    }

    pub async fn get_state(&self, user_id: &str, protocol: ProtocolType) -> Option<UserTrafficState> {
        self.states
            .read()
            .await
            .get(&(user_id.to_string(), protocol))
            .map(|s: dashmap::mapref::one::Ref<'_, (String, ProtocolType), UserTrafficState>| s.clone())
    }

    pub async fn can_connect(&self, user_id: &str, protocol: ProtocolType) -> bool {
        match self.get_state(user_id, protocol).await {
            Some(state) => state.can_connect(),
            None => {
                warn!("Denying unknown user {} on {}", user_id, protocol.as_str());
                false
            }
        }
    }

    pub async fn record_traffic(
        &self,
        user_id: &str,
        protocol: ProtocolType,
        bytes_in: u64,
        bytes_out: u64,
    ) {
        let key: (String, ProtocolType) = (user_id.to_string(), protocol);
        if let Some(mut state) = self.states.write().await.get_mut(&key) {
            state.used_bytes = state.used_bytes.saturating_add(bytes_in + bytes_out);
        }

        *self.total_bytes.write().await += bytes_in + bytes_out;
    }

    pub async fn connection_opened(&self, user_id: &str, protocol: ProtocolType) {
        let key: (String, ProtocolType) = (user_id.to_string(), protocol);
        if let Some(mut state) = self.states.write().await.get_mut(&key) {
            state.active_connections += 1;
        }
    }

    pub async fn connection_closed(&self, user_id: &str, protocol: ProtocolType) {
        let key: (String, ProtocolType) = (user_id.to_string(), protocol);
        if let Some(mut state) = self.states.write().await.get_mut(&key) {
            state.active_connections = state.active_connections.saturating_sub(1);
        }
    }

    pub async fn total_bytes(&self) -> u64 {
        *self.total_bytes.read().await
    }

    pub async fn get_all_states(&self) -> Vec<UserTrafficState> {
        self.states.read().await.iter().map(|s: dashmap::mapref::multiple::RefMulti<'_, (String, ProtocolType), UserTrafficState>| s.clone()).collect()
    }
}

#[derive(Debug, Clone)]
pub struct ConnectionInfo {
    pub user_id: String,
    pub protocol: ProtocolType,
    pub client_addr: SocketAddr,
    pub target_addr: String,
    pub target_port: u16,
    pub is_udp: bool,
    pub started_at: Instant,
}

#[derive(Debug, Clone)]
pub struct ConnectionResult {
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub duration: Duration,
}

#[async_trait::async_trait]
pub trait ProtocolHandler: Send + Sync {
    fn protocol_type(&self) -> ProtocolType;

    async fn handle_tcp(
        &self,
        stream: TcpStream,
        client_addr: SocketAddr,
        meter: Arc<TrafficMeter>,
    ) -> Result<ConnectionResult>;

    async fn handle_udp(
        &self,
        data: Bytes,
        client_addr: SocketAddr,
        meter: Arc<TrafficMeter>,
    ) -> Result<Bytes>;

    fn supports_udp(&self) -> bool {
        false
    }

    fn supports_decoy(&self) -> bool {
        false
    }
}

#[derive(Clone)]
pub struct ProtocolRegistry {
    handlers: Arc<RwLock<dashmap::DashMap<ProtocolType, Arc<dyn ProtocolHandler>>>>,
    meter: Arc<TrafficMeter>,
}

impl ProtocolRegistry {
    pub fn new() -> Self {
        Self {
            handlers: Arc::new(RwLock::new(dashmap::DashMap::new())),
            meter: Arc::new(TrafficMeter::new()),
        }
    }

    pub async fn register(&self, handler: Arc<dyn ProtocolHandler>) {
        let protocol = handler.protocol_type();
        self.handlers.write().await.insert(protocol, handler);
        debug!("Registered protocol handler: {}", protocol.as_str());
    }

    pub async fn get(&self, protocol: ProtocolType) -> Result<Arc<dyn ProtocolHandler>> {
        self.handlers
            .read()
            .await
            .get(&protocol)
            .map(|h: dashmap::mapref::one::Ref<'_, ProtocolType, Arc<dyn ProtocolHandler + 'static>>| h.clone())
            .ok_or_else(|| anyhow!("Protocol not registered: {}", protocol.as_str()))
    }

    pub fn meter(&self) -> Arc<TrafficMeter> {
        Arc::clone(&self.meter)
    }

    pub async fn protocols(&self) -> Vec<ProtocolType> {
        self.handlers.read().await.iter().map(|e: dashmap::mapref::multiple::RefMulti<'_, ProtocolType, Arc<dyn ProtocolHandler + 'static>>| *e.key()).collect()
    }
}

pub async fn proxy_tcp_with_metering(
    mut client: TcpStream,
    mut target: TcpStream,
    meter: Arc<TrafficMeter>,
    user_id: String,
    protocol: ProtocolType,
) -> Result<(u64, u64)> {
    let (mut client_reader, mut client_writer) = client.split();
    let (mut target_reader, mut target_writer) = target.split();
    let client_to_target_bytes: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    let target_to_client_bytes: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    let c2t_counter: Arc<AtomicU64> = Arc::clone(&client_to_target_bytes);
    let t2c_counter: Arc<AtomicU64> = Arc::clone(&target_to_client_bytes);
    let client_to_target: Pin<Box<dyn Future<Output = Result<(), std::io::Error>> + Send>>  = Box::pin(async {
        let mut buf: [u8; 8192] = [0u8; 8192];
        loop {
            let n: usize = client_reader.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            target_writer.write_all(&buf[..n]).await?;
            c2t_counter.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok::<(), std::io::Error>(())
    });
    let target_to_client: Pin<Box<dyn Future<Output = Result<(), std::io::Error>> + Send>> = Box::pin(async {
        let mut buf: [u8; 8192] = [0u8; 8192];
        loop {
            let n: usize = target_reader.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            client_writer.write_all(&buf[..n]).await?;
            t2c_counter.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok::<(), std::io::Error>(())
    });

    tokio::select! {
        result = client_to_target => { result?; }
        result = target_to_client => { result?; }
    }

    let bytes_in: u64 = client_to_target_bytes.load(Ordering::Relaxed);
    let bytes_out: u64 = target_to_client_bytes.load(Ordering::Relaxed);

    meter.record_traffic(&user_id, protocol, bytes_in, bytes_out).await;

    Ok((bytes_in, bytes_out))
}