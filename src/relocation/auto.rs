use crate::db::models::Node;
use anyhow::{Result, anyhow};
use bytes::{Buf, Bytes, BytesMut};
use dashmap::DashMap;
use dashmap::mapref::entry::Entry;
use futures::stream::{self, StreamExt};
use futures_util;
use h3::client::builder;
use h3::quic::{RecvStream, SendStream};
use h3_quinn::Connection;
use http::{Method, Request, StatusCode};
use quinn::ClientConfig;
use quinn::Endpoint;
use rand::RngExt;
use rand::rng;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Notify, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

const MAX_HISTORY: usize = 5000;
const HEALTH_CHECK_TIMEOUT_SECS: u64 = 5;
const RELOCATION_WINDOW_SECS: u64 = 60;
const RELOCATION_DEADLINE_SECS: u64 = 45;
const STUCK_RELOCATING_SECS: u64 = 120;
const HEALTH_CHECK_CONCURRENCY: usize = 32;
const WS_OPCODE_TEXT: u8 = 0x1;
const WS_OPCODE_CONTINUATION: u8 = 0x0;
const WS_OPCODE_BINARY: u8 = 0x2;
const WS_OPCODE_PING: u8 = 0x9;
const WS_OPCODE_PONG: u8 = 0xA;
const WS_OPCODE_CLOSE: u8 = 0x8;
const WS_FIN_BIT: u8 = 0x80;
const WS_MASK_BIT: u8 = 0x80;
const WS_LEN_16BIT: u8 = 126;
const WS_LEN_64BIT: u8 = 127;
const MAX_WS_PAYLOAD_LEN: usize = u16::MAX as usize;
const MAX_WS_FRAME_PAYLOAD: usize = 1024 * 1024;
const MAX_WS_MESSAGE_PAYLOAD: usize = 4 * 1024 * 1024;
const WS_SEC_VERSION: &str = "13";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsFrame {
    pub fin: bool,
    pub opcode: u8,
    pub payload: Bytes,
    pub masked: bool,
}

#[derive(Debug, Default)]
struct WsFragmentState {
    buffer: BytesMut,
    opcode: Option<u8>,
    payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatcherState {
    Stopped,
    Running,
    Stopping,
}

#[derive(Debug)]
pub struct TrafficAbortError;

impl std::fmt::Display for TrafficAbortError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "node received traffic during relocation")
    }
}

impl std::error::Error for TrafficAbortError {}

#[derive(Debug)]
pub struct RelocationManager {
    nodes: Arc<DashMap<Uuid, RelocatableNode>>,
    history: Arc<Mutex<VecDeque<RelocationEvent>>>,
    config: Arc<RelocationConfig>,
    metrics: Arc<RelocationMetrics>,
    targets: Arc<DashMap<Uuid, RelocationTarget>>,
    relocation_window: Arc<std::sync::Mutex<VecDeque<(u64, Instant)>>>,
    rate_slot_seq: Arc<AtomicU64>,
    watcher_handle: Arc<std::sync::Mutex<Option<JoinHandle<()>>>>,
    watcher_state: Arc<Mutex<WatcherState>>,
    shutdown_notify: Arc<Notify>,
    shutdown: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
    quic_endpoint: Arc<QuicEndpoints>,
}

#[derive(Debug)]
struct QuicEndpoints {
    primary: Endpoint,
    fallback: Option<Endpoint>,
}

#[derive(Debug, Clone)]
pub struct RelocatableNode {
    pub id: Uuid,
    pub node: Node,
    pub status: RelocationStatus,
    pub location: Location,
    pub previous_locations: Vec<Location>,
    pub created_at: Instant,
    pub last_traffic_at: Instant,
    pub traffic_generation: u64,
    pub last_relocation_at: Option<Instant>,
    pub kill_count: u32,
    pub relocation_count: u32,
    pub relocation_attempt_count: u32,
    pub kill_threshold: u32,
    pub generation: u64,
    pub relocating_at: Option<Instant>,
    pub previous_status_before_relocation: Option<RelocationStatus>,
    pub health_check_epoch: u64,
    pub current_target_id: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub struct KillCheckResult {
    pub threshold_reached: bool,
    pub newly_detected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RelocationStatus {
    Active,
    Relocating,
    Relocated,
    Dead,
    Pending,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Location {
    pub address: String,
    pub port: u16,
    pub ws_path: Option<String>,
    pub uuid: String,
    pub flow: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RelocationTarget {
    pub id: Uuid,
    pub location: Location,
    pub active_connections: u32,
    pub reserved_connections: u32,
    pub max_connections: u32,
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

#[derive(Clone, Debug)]
pub struct RelocationConfig {
    pub max_relocations_per_minute: u32,
    pub min_lifetime_seconds: u64,
    pub kill_threshold: u32,
    pub relocation_cooldown: Duration,
    pub max_attempts: u32,
    pub max_connections_per_target: u32,
}

impl RelocationConfig {
    pub fn validate(&self) -> Result<()> {
        if self.max_relocations_per_minute == 0 {
            return Err(anyhow!("max_relocations_per_minute must be non-zero"));
        }
        if self.kill_threshold == 0 {
            return Err(anyhow!("kill_threshold must be non-zero"));
        }
        if self.max_attempts == 0 {
            return Err(anyhow!("max_attempts must be non-zero"));
        }
        if self.min_lifetime_seconds == 0 {
            return Err(anyhow!("min_lifetime_seconds must be non-zero"));
        }
        if self.max_connections_per_target == 0 {
            return Err(anyhow!("max_connections_per_target must be non-zero"));
        }
        Ok(())
    }
}

impl Default for RelocationConfig {
    fn default() -> Self {
        Self {
            max_relocations_per_minute: 100,
            min_lifetime_seconds: 60,
            kill_threshold: 3,
            relocation_cooldown: Duration::from_secs(15),
            max_attempts: 10,
            max_connections_per_target: 100,
        }
    }
}

#[derive(Debug)]
pub struct RelocationMetricsInner {
    pub total_relocations: u64,
    pub successful_relocations: u64,
    pub failed_relocations: u64,
    pub avg_relocation_time: VecDeque<u64>,
    pub kill_count_total: u64,
    pub active_nodes: u32,
    pub pending_relocations: u32,
    pub ws_unsolicited_pong: u64,
    pub health_check_total: u64,
    pub health_check_success: u64,
    pub health_check_failed: u64,
    pub rate_limit_rejected: u64,
}

#[derive(Debug, Clone)]
pub struct RelocationMetrics {
    pub inner: Arc<Mutex<RelocationMetricsInner>>,
}

impl RelocationMetrics {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RelocationMetricsInner {
                total_relocations: 0,
                successful_relocations: 0,
                failed_relocations: 0,
                avg_relocation_time: VecDeque::with_capacity(1000),
                kill_count_total: 0,
                active_nodes: 0,
                pending_relocations: 0,
                ws_unsolicited_pong: 0,
                health_check_total: 0,
                health_check_success: 0,
                health_check_failed: 0,
                rate_limit_rejected: 0,
            })),
        }
    }

    pub async fn record_relocation(&self, duration_ms: u64, successful: bool) {
        let mut inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.inner.lock().await;
        inner.total_relocations += 1;
        if successful {
            inner.successful_relocations += 1;
        } else {
            inner.failed_relocations += 1;
        }
        inner.avg_relocation_time.push_back(duration_ms);
        if inner.avg_relocation_time.len() > 1000 {
            inner.avg_relocation_time.pop_front();
        }
    }

    pub async fn record_kill(&self) {
        let mut inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.inner.lock().await;
        inner.kill_count_total += 1;
    }

    pub async fn update_active_nodes(&self, count: u32) {
        let mut inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.inner.lock().await;
        inner.active_nodes = count;
    }

    pub async fn update_pending_relocations(&self, count: u32) {
        let mut inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.inner.lock().await;
        inner.pending_relocations = count;
    }

    pub async fn record_ws_unsolicited_pong(&self) {
        let mut inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.inner.lock().await;
        inner.ws_unsolicited_pong += 1;
    }

    pub async fn record_health_check(&self, successful: bool) {
        let mut inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.inner.lock().await;
        inner.health_check_total += 1;
        if successful {
            inner.health_check_success += 1;
        } else {
            inner.health_check_failed += 1;
        }
    }

    pub async fn record_rate_limit_rejected(&self) {
        let mut inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.inner.lock().await;
        inner.rate_limit_rejected += 1;
    }
}

impl Default for RelocationMetrics {
    fn default() -> Self {
        Self::new()
    }
}

pub fn encode_ws_frame(payload: &[u8], opcode: u8, mask: bool, fin: bool) -> Bytes {
    let len: usize = payload.len();
    let mut out: Vec<u8> = Vec::with_capacity(2 + len + if mask { 4 } else { 0 });
    let b0: u8 = if fin { WS_FIN_BIT } else { 0x00 } | opcode;
    out.push(b0);
    match len {
        0..=125 => {
            out.push(if mask { WS_MASK_BIT } else { 0x00 } | len as u8);
        }
        126..=MAX_WS_PAYLOAD_LEN => {
            out.push(if mask { WS_MASK_BIT } else { 0x00 } | WS_LEN_16BIT);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        _ => {
            out.push(if mask { WS_MASK_BIT } else { 0x00 } | WS_LEN_64BIT);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    if mask {
        let mut key: [u8; 4] = [0; 4];
        rand::rng().fill(&mut key);
        out.extend_from_slice(&key);
        for (i, b) in payload.iter().enumerate() {
            out.push(b ^ key[i % 4]);
        }
    } else {
        out.extend_from_slice(payload);
    }
    Bytes::from(out)
}

pub fn try_parse_ws_frame(buf: &[u8], from_server: bool) -> Result<Option<(usize, WsFrame)>> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let b0: u8 = buf[0];
    let b1: u8 = buf[1];
    let fin: bool = b0 & WS_FIN_BIT != 0;
    let opcode: u8 = b0 & 0x0f;
    let masked: bool = b1 & WS_MASK_BIT != 0;
    let len: u8 = b1 & 0x7f;
    let is_control: bool = opcode & 0x8 != 0;
    if b0 & 0x70 != 0 {
        return Err(anyhow!("WebSocket reserved bits must be zero"));
    }
    if !matches!(opcode, 0x0 | 0x1 | 0x2 | 0x8 | 0x9 | 0xA) {
        return Err(anyhow!("WebSocket reserved opcode: 0x{:x}", opcode));
    }
    if is_control && !fin {
        return Err(anyhow!("WebSocket control frames must have FIN set"));
    }
    if is_control && len > 125 {
        return Err(anyhow!("WebSocket control frame payload exceeds 125 bytes"));
    }
    let ext_len: usize = match len {
        0..=125 => 0,
        WS_LEN_16BIT => 2,
        WS_LEN_64BIT => 8,
        _ => unreachable!(),
    };
    if buf.len() < 2 + ext_len {
        return Ok(None);
    }
    let payload_len: u64 = match len {
        0..=125 => len as u64,
        WS_LEN_16BIT => u16::from_be_bytes([buf[2], buf[3]]) as u64,
        WS_LEN_64BIT => {
            let high: u64 = u64::from_be_bytes([
                buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
            ]);
            if high >> 63 != 0 {
                return Err(anyhow!("WebSocket 64-bit length high bit set"));
            }
            if high <= u16::MAX as u64 {
                return Err(anyhow!(
                    "WebSocket 64-bit length non-minimal (should use 16-bit)"
                ));
            }
            high
        }
        _ => unreachable!(),
    };
    if payload_len <= 125 && len != payload_len as u8 {
        return Err(anyhow!("WebSocket non-minimal length encoding"));
    }
    if len == WS_LEN_16BIT && payload_len < 126 {
        return Err(anyhow!("WebSocket non-minimal 16-bit length encoding"));
    }
    if payload_len > MAX_WS_FRAME_PAYLOAD as u64 {
        return Err(anyhow!("WebSocket frame payload exceeds limit"));
    }
    let header_len: usize = 2 + ext_len + if masked { 4 } else { 0 };
    if buf.len() < header_len.saturating_add(payload_len as usize) {
        return Ok(None);
    }
    if from_server && masked {
        return Err(anyhow!("WebSocket frame from server must not be masked"));
    }
    if !from_server && !masked {
        return Err(anyhow!("WebSocket frame from client must be masked"));
    }
    let key_start: usize = 2 + ext_len;
    let payload_start: usize = header_len;
    let payload_end: usize = payload_start.saturating_add(payload_len as usize);
    let mut payload: Vec<u8> = buf[payload_start..payload_end].to_vec();
    if masked {
        let key: &[u8] = &buf[key_start..key_start + 4];
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= key[i % 4];
        }
    }
    if opcode == WS_OPCODE_CLOSE {
        if payload.len() == 1 {
            return Err(anyhow!("WebSocket close frame payload must not be 1 byte"));
        }
        if payload.len() >= 2 {
            let code: u16 = u16::from_be_bytes([payload[0], payload[1]]);
            if code == 1005 || code == 1006 {
                return Err(anyhow!("WebSocket close code {} must not be sent", code));
            }
        }
    }
    Ok(Some((
        payload_end,
        WsFrame {
            fin,
            opcode,
            payload: Bytes::from(payload),
            masked,
        },
    )))
}

async fn recv_ws_message<S>(
    stream: &mut h3::client::RequestStream<S, Bytes>,
    deadline: Instant,
    frag_state: &mut WsFragmentState,
    metrics: &RelocationMetrics,
) -> Result<Option<(Bytes, u8)>>
where
    S: RecvStream + SendStream<Bytes>,
{
    let tokio_deadline: tokio::time::Instant = tokio::time::Instant::from_std(deadline);
    loop {
        if let Some((consumed, frame)) = try_parse_ws_frame(&frag_state.buffer, true)? {
            frag_state.buffer.advance(consumed);

            match frame.opcode {
                WS_OPCODE_CONTINUATION => {
                    if frag_state.opcode.is_none() {
                        return Err(anyhow!(
                            "WebSocket continuation frame without starting frame"
                        ));
                    }
                    frag_state.payload.extend_from_slice(&frame.payload);
                    if frag_state.payload.len() > MAX_WS_MESSAGE_PAYLOAD {
                        return Err(anyhow!("WebSocket assembled message exceeds limit"));
                    }
                    if frame.fin {
                        let opcode: u8 = frag_state
                            .opcode
                            .take()
                            .ok_or_else(|| anyhow!("Missing fragmented message opcode"))?;
                        let payload: Bytes = Bytes::from(std::mem::take(&mut frag_state.payload));
                        return Ok(Some((payload, opcode)));
                    }
                }
                WS_OPCODE_TEXT | WS_OPCODE_BINARY => {
                    if frag_state.opcode.is_some() {
                        return Err(anyhow!("WebSocket new message while fragmenting"));
                    }
                    if frame.fin {
                        return Ok(Some((frame.payload, frame.opcode)));
                    } else {
                        frag_state.opcode = Some(frame.opcode);
                        frag_state.payload.extend_from_slice(&frame.payload);
                        if frag_state.payload.len() > MAX_WS_MESSAGE_PAYLOAD {
                            return Err(anyhow!("WebSocket assembled message exceeds limit"));
                        }
                    }
                }
                WS_OPCODE_PING => {
                    let pong: Bytes = encode_ws_frame(&frame.payload, WS_OPCODE_PONG, true, true);
                    match tokio::time::timeout_at(tokio_deadline, stream.send_data(pong)).await {
                        Ok(Ok(())) => {}
                        _ => return Err(anyhow!("WebSocket PONG send failed or timed out")),
                    }
                }
                WS_OPCODE_PONG => {
                    metrics.record_ws_unsolicited_pong().await;
                }
                WS_OPCODE_CLOSE => {
                    return Ok(None);
                }
                _ => unreachable!(),
            }
        } else {
            let chunk = match tokio::time::timeout_at(tokio_deadline, stream.recv_data()).await {
                Ok(Ok(Some(chunk))) => chunk,
                Ok(Ok(None)) => return Ok(None),
                _ => return Err(anyhow!("WebSocket response read failed")),
            };
            let mut chunk = chunk;
            frag_state
                .buffer
                .extend_from_slice(&chunk.copy_to_bytes(chunk.remaining()));
        }
    }
}

struct H3Driver(JoinHandle<()>);

impl Drop for H3Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug)]
struct NodeRelocationGuard {
    nodes: Arc<DashMap<Uuid, RelocatableNode>>,
    targets: Arc<DashMap<Uuid, RelocationTarget>>,
    node_id: Uuid,
    generation: u64,
    previous_status: RelocationStatus,
    previous_target_id: Option<Uuid>,
    reserved_target_id: Option<Uuid>,
    new_target_committed: bool,
    committed: AtomicBool,
    old_target_decremented: bool,
}

impl Drop for NodeRelocationGuard {
    fn drop(&mut self) {
        if self.committed.load(Ordering::SeqCst) {
            return;
        }
        if self.old_target_decremented {
            if let Some(old_tid) = self.previous_target_id {
                if let Some(mut t) = self.targets.get_mut(&old_tid) {
                    t.active_connections = t.active_connections.saturating_add(1);
                }
            }
        }
        if self.new_target_committed {
            if let Some(new_tid) = self.reserved_target_id {
                if let Some(mut t) = self.targets.get_mut(&new_tid) {
                    if t.active_connections > 0 {
                        t.active_connections -= 1;
                    }
                    t.reserved_connections = t.reserved_connections.saturating_add(1);
                }
            }
        }
        if let Some(mut n) = self.nodes.get_mut(&self.node_id) {
            if n.generation == self.generation && n.status == RelocationStatus::Relocating {
                n.status = self.previous_status.clone();
                n.relocating_at = None;
                n.previous_status_before_relocation = None;
                n.current_target_id = self.previous_target_id;
            }
        }
    }
}

#[derive(Debug)]
struct CapacityRollbackGuard {
    targets: Arc<DashMap<Uuid, RelocationTarget>>,
    target_id: Uuid,
    armed: AtomicBool,
    committed: AtomicBool,
}

impl Drop for CapacityRollbackGuard {
    fn drop(&mut self) {
        if !self.armed.load(Ordering::SeqCst) || self.committed.load(Ordering::SeqCst) {
            return;
        }
        if let Some(mut t) = self.targets.get_mut(&self.target_id) {
            if t.active_connections > 0 {
                t.active_connections -= 1;
            } else {
                tracing::error!(
                    "Target {} capacity rollback invariant violated: active_connections == 0",
                    self.target_id
                );
            }
        }
    }
}

#[derive(Debug)]
struct TargetReservationGuard {
    targets: Arc<DashMap<Uuid, RelocationTarget>>,
    target_id: Uuid,
    armed: AtomicBool,
    committed: AtomicBool,
}

#[derive(Debug)]
struct RateSlotGuard {
    relocation_window: Arc<std::sync::Mutex<VecDeque<(u64, Instant)>>>,
    slot_id: u64,
    committed: AtomicBool,
}

impl Drop for RateSlotGuard {
    fn drop(&mut self) {
        if self.committed.load(Ordering::SeqCst) {
            return;
        }
        let mut window: std::sync::MutexGuard<'_, VecDeque<(u64, Instant)>> =
            self.relocation_window.lock().unwrap_or_else(
                |e: std::sync::PoisonError<std::sync::MutexGuard<'_, VecDeque<(u64, Instant)>>>| {
                    e.into_inner()
                },
            );
        if let Some(pos) = window.iter().position(|(id, _)| *id == self.slot_id) {
            window.remove(pos);
        }
    }
}

impl Drop for TargetReservationGuard {
    fn drop(&mut self) {
        if !self.armed.load(Ordering::SeqCst) || self.committed.load(Ordering::SeqCst) {
            return;
        }
        if let Some(mut t) = self.targets.get_mut(&self.target_id) {
            if t.reserved_connections > 0 {
                t.reserved_connections -= 1;
            } else {
                tracing::error!(
                    "Target {} reservation rollback invariant violated: reserved_connections == 0",
                    self.target_id
                );
            }
        }
    }
}

impl RelocationManager {
    pub async fn new(config: RelocationConfig) -> Result<Self> {
        config.validate()?;
        let (shutdown_tx, _) = watch::channel(false);

        let quic_config: ClientConfig = ClientConfig::try_with_platform_verifier()?;
        let primary: Option<Endpoint> = Endpoint::client("0.0.0.0:0".parse().unwrap()).ok();
        let fallback: Option<Endpoint> = Endpoint::client("[::]:0".parse().unwrap()).ok();
        let (mut primary, mut fallback) = match (primary, fallback) {
            (Some(p), f) => (p, f),
            (None, Some(f)) => (f, None),
            (None, None) => return Err(anyhow!("Failed to bind any QUIC endpoint")),
        };
        primary.set_default_client_config(quic_config.clone());
        if let Some(ref mut e) = fallback {
            e.set_default_client_config(quic_config);
        }

        Ok(Self {
            nodes: Arc::new(DashMap::new()),
            history: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_HISTORY))),
            config: Arc::new(config),
            metrics: Arc::new(RelocationMetrics::new()),
            targets: Arc::new(DashMap::new()),
            relocation_window: Arc::new(std::sync::Mutex::new(VecDeque::new())),
            rate_slot_seq: Arc::new(AtomicU64::new(0)),
            watcher_handle: Arc::new(std::sync::Mutex::new(None)),

            watcher_state: Arc::new(Mutex::new(WatcherState::Stopped)),
            shutdown_notify: Arc::new(Notify::new()),
            shutdown: Arc::new(AtomicBool::new(false)),
            shutdown_tx,
            quic_endpoint: Arc::new(QuicEndpoints { primary, fallback }),
        })
    }

    pub async fn init_metrics(&self) -> Result<()> {
        Ok(())
    }

    pub async fn add_relocation_target(&self, id: Uuid, location: Location) -> Result<()> {
        match self.targets.entry(id) {
            Entry::Occupied(_) => Err(anyhow!("Target {} already exists", id)),
            Entry::Vacant(entry) => {
                entry.insert(RelocationTarget {
                    id,
                    location,
                    active_connections: 0,
                    reserved_connections: 0,
                    max_connections: self.config.max_connections_per_target,
                });
                Ok(())
            }
        }
    }

    pub async fn add_node(&self, node: Node, target_id: Option<Uuid>) -> Result<Uuid> {
        let location: Location = Location {
            address: node.address.clone(),
            port: node.port,
            ws_path: node.ws_path.clone(),
            uuid: node.uuid.clone(),
            flow: node.flow.clone(),
        };

        let mut relocatable: RelocatableNode = RelocatableNode {
            id: node.id,
            node: node.clone(),
            status: RelocationStatus::Active,
            location: location.clone(),
            previous_locations: Vec::new(),
            created_at: Instant::now(),
            last_traffic_at: Instant::now(),
            traffic_generation: 0,
            last_relocation_at: None,
            kill_count: 0,
            relocation_count: 0,
            relocation_attempt_count: 0,
            kill_threshold: self.config.kill_threshold,
            generation: 0,
            relocating_at: None,
            current_target_id: None,
            previous_status_before_relocation: None,
            health_check_epoch: 0,
        };

        match self.nodes.entry(node.id) {
            Entry::Occupied(_) => Err(anyhow!("Node {} already exists", node.id)),
            Entry::Vacant(entry) => {
                if let Some(tid) = target_id {
                    let capacity_guard: CapacityRollbackGuard = CapacityRollbackGuard {
                        targets: Arc::clone(&self.targets),
                        target_id: tid,
                        armed: AtomicBool::new(false),
                        committed: AtomicBool::new(false),
                    };
                    if let Some(mut t) = self.targets.get_mut(&tid) {
                        let used: u32 = t.active_connections.saturating_add(t.reserved_connections);
                        if used >= t.max_connections {
                            return Err(anyhow!(
                                "Target {} has no available capacity (used={}, max={})",
                                tid,
                                used,
                                t.max_connections
                            ));
                        }
                        t.active_connections = t.active_connections.saturating_add(1);
                        relocatable.current_target_id = Some(tid);
                    } else {
                        return Err(anyhow!("Target {} not found", tid));
                    }
                    capacity_guard.armed.store(true, Ordering::SeqCst);
                    entry.insert(relocatable);
                    capacity_guard.committed.store(true, Ordering::SeqCst);
                    tracing::info!("?? Node {} added to relocation system", node.id);
                    Ok(node.id)
                } else {
                    entry.insert(relocatable);
                    tracing::info!("?? Node {} added to relocation system", node.id);
                    Ok(node.id)
                }
            }
        }
    }

    pub async fn record_traffic(&self, id: Uuid) {
        if let Some(mut n) = self.nodes.get_mut(&id) {
            n.last_traffic_at = Instant::now();
            n.traffic_generation = n.traffic_generation.wrapping_add(1);
        }
    }

    pub async fn relocate_node(
        &self,
        id: Uuid,
        reason: RelocationReason,
        snapshot_generation: Option<u64>,
        snapshot_epoch: Option<u64>,
    ) -> Result<(Location, RelocationEvent)> {
        let start: Instant = Instant::now();
        let operation_deadline: Instant = start + Duration::from_secs(RELOCATION_DEADLINE_SECS);
        let (
            old_location,
            previous_target_id,
            generation,
            mut guard,
            _traffic_at_reservation,
            traffic_generation_at_reservation,
        ) = {
            let mut n: dashmap::mapref::one::RefMut<'_, Uuid, RelocatableNode> = self
                .nodes
                .get_mut(&id)
                .ok_or_else(|| anyhow!("Node {} not found", id))?;
            if n.status == RelocationStatus::Relocating {
                if let Some(relocating_at) = n.relocating_at {
                    if relocating_at.elapsed() >= Duration::from_secs(STUCK_RELOCATING_SECS) {
                        let previous_status: RelocationStatus = n
                            .previous_status_before_relocation
                            .clone()
                            .unwrap_or(RelocationStatus::Active);
                        n.status = previous_status;
                        n.relocating_at = None;
                        n.previous_status_before_relocation = None;
                        n.generation = n.generation.wrapping_add(1);
                    } else {
                        return Err(anyhow!("Node {} is already relocating", id));
                    }
                } else {
                    return Err(anyhow!("Node {} is already relocating", id));
                }
            }
            if snapshot_generation.is_some_and(|g: u64| n.generation != g) {
                return Err(anyhow!("Node {} generation changed since snapshot", id));
            }
            if snapshot_epoch.is_some_and(|e: u64| n.health_check_epoch != e) {
                return Err(anyhow!(
                    "Node {} health-check epoch changed since snapshot",
                    id
                ));
            }
            if n.status == RelocationStatus::Dead {
                return Err(anyhow!("Node {} is dead, refusing relocation", id));
            }
            if !matches!(
                n.status,
                RelocationStatus::Active | RelocationStatus::Relocated
            ) {
                return Err(anyhow!(
                    "Node {} status {:?} cannot be relocated",
                    id,
                    n.status
                ));
            }
            if !Self::can_relocate(&n, &self.config) {
                return Err(anyhow!("Node {} cannot be relocated now", id));
            }
            let generation: u64 = n.generation.wrapping_add(1);
            let previous_status: RelocationStatus = n.status.clone();
            let old_location: Location = n.location.clone();
            let previous_target_id: Option<Uuid> = n.current_target_id;
            let _traffic_at_reservation: Instant = n.last_traffic_at;
            let traffic_generation_at_reservation: u64 = n.traffic_generation;
            n.generation = generation;
            n.status = RelocationStatus::Relocating;
            n.relocating_at = Some(Instant::now());
            n.previous_status_before_relocation = Some(previous_status.clone());
            let guard: NodeRelocationGuard = NodeRelocationGuard {
                nodes: Arc::clone(&self.nodes),
                targets: Arc::clone(&self.targets),
                node_id: id,
                generation,
                previous_status: previous_status.clone(),
                previous_target_id,
                reserved_target_id: None,
                new_target_committed: false,
                committed: AtomicBool::new(false),
                old_target_decremented: false,
            };
            (
                old_location,
                previous_target_id,
                generation,
                guard,
                _traffic_at_reservation,
                traffic_generation_at_reservation,
            )
        };
        let rate_slot_guard: RateSlotGuard = self.reserve_rate_slot().await?;
        {
            let mut n = self
                .nodes
                .get_mut(&id)
                .ok_or_else(|| anyhow!("Node {} disappeared during relocation", id))?;
            if n.generation != generation || n.status != RelocationStatus::Relocating {
                return Err(anyhow!("Stale relocation for node {}", id));
            }
            n.relocation_attempt_count = n.relocation_attempt_count.saturating_add(1);
        }
        let (new_location, reserved_target_id, mut target_guard) = match self
            .generate_healthy_location(
                previous_target_id,
                Some(id),
                Some(generation),
                operation_deadline,
            )
            .await
        {
            Ok((location, target_id, target_guard)) => {
                guard.reserved_target_id = Some(target_id);
                (location, Some(target_id), Some(target_guard))
            }
            Err(error) => {
                self.metrics
                    .record_relocation(start.elapsed().as_millis() as u64, false)
                    .await;
                return Err(error);
            }
        };
        if let Some(old_tid) = previous_target_id {
            if self.targets.get(&old_tid).is_none() {
                drop(guard);
                drop(target_guard);
                self.metrics
                    .record_relocation(start.elapsed().as_millis() as u64, false)
                    .await;
                return Err(anyhow!("Old target {} missing for node {}", old_tid, id));
            }
        }
        if let Some(tid) = reserved_target_id {
            if self.targets.get(&tid).is_none() {
                drop(guard);
                drop(target_guard);
                self.metrics
                    .record_relocation(start.elapsed().as_millis() as u64, false)
                    .await;
                return Err(anyhow!("New target {} missing for node {}", tid, id));
            }
        }

        let mut new_target_committed: bool = false;
        let commit_result: Result<(), anyhow::Error> = (|| {
            if let Some(old_tid) = previous_target_id {
                if self.targets.get(&old_tid).is_none() {
                    return Err(anyhow!("Old target {} missing for node {}", old_tid, id));
                }
                let t = self
                    .targets
                    .get(&old_tid)
                    .ok_or_else(|| anyhow!("Old target {} disappeared during commit", old_tid))?;
                if t.active_connections == 0 {
                    return Err(anyhow!(
                        "Target {} capacity invariant violated: active_connections == 0, aborting commit",
                        old_tid
                    ));
                }
            }
            if let Some(tid) = reserved_target_id {
                if self.targets.get(&tid).is_none() {
                    return Err(anyhow!("New target {} missing for node {}", tid, id));
                }
                let t = self
                    .targets
                    .get(&tid)
                    .ok_or_else(|| anyhow!("New target {} disappeared during commit", tid))?;
                if t.reserved_connections == 0 {
                    return Err(anyhow!(
                        "Target {} reservation invariant violated: reserved_connections == 0",
                        tid
                    ));
                }
                if t.active_connections >= t.max_connections {
                    return Err(anyhow!(
                        "Target {} capacity invariant violated: active_connections ({}) >= max ({})",
                        tid,
                        t.active_connections,
                        t.max_connections
                    ));
                }
            }
            let mut n: dashmap::mapref::one::RefMut<'_, Uuid, RelocatableNode> = self
                .nodes
                .get_mut(&id)
                .ok_or_else(|| anyhow!("Node {} disappeared during relocation", id))?;
            if n.generation != generation {
                return Err(anyhow!("Concurrent relocation detected for node {}", id));
            }
            if n.traffic_generation != traffic_generation_at_reservation {
                return Err(TrafficAbortError.into());
            }
            if let Some(tid) = reserved_target_id {
                let mut target: dashmap::mapref::one::RefMut<'_, Uuid, RelocationTarget> = self
                    .targets
                    .get_mut(&tid)
                    .ok_or_else(|| anyhow!("New target {} disappeared during commit", tid))?;
                target.active_connections = target.active_connections.saturating_add(1);
                target.reserved_connections = target.reserved_connections.saturating_sub(1);
            }
            // Mark new target committed IMMEDIATELY after mutation
            new_target_committed = true;
            if let Some(old_tid) = previous_target_id {
                let mut t: dashmap::mapref::one::RefMut<'_, Uuid, RelocationTarget> = self
                    .targets
                    .get_mut(&old_tid)
                    .ok_or_else(|| anyhow!("Old target {} disappeared during commit", old_tid))?;
                t.active_connections -= 1;
                guard.old_target_decremented = true;
            }
            n.previous_locations.push(old_location.clone());
            let prev_len: usize = n.previous_locations.len();
            if prev_len > 50 {
                n.previous_locations.drain(..prev_len - 50);
            }
            n.location = new_location.clone();
            n.node.address = new_location.address.clone();
            n.node.port = new_location.port;
            n.node.uuid = new_location.uuid.clone();
            n.node.ws_path = new_location.ws_path.clone();
            n.node.flow = new_location.flow.clone();
            n.relocation_count = n.relocation_count.saturating_add(1);
            n.kill_count = 0;
            n.last_traffic_at = Instant::now();
            n.last_relocation_at = Some(Instant::now());
            n.status = RelocationStatus::Relocated;
            n.relocating_at = None;
            n.previous_status_before_relocation = None;
            n.current_target_id = reserved_target_id;
            n.relocation_attempt_count = 0;
            guard.new_target_committed = new_target_committed;
            guard.committed.store(true, Ordering::SeqCst);
            if let Some(ref mut tg) = target_guard {
                tg.committed.store(true, Ordering::SeqCst);
            }
            rate_slot_guard.committed.store(true, Ordering::SeqCst);

            Ok(())
        })();
        match commit_result {
            Ok(()) => {
                let duration_ms: u64 = start.elapsed().as_millis() as u64;
                let event: RelocationEvent = RelocationEvent {
                    node_id: id,
                    old_location: old_location.clone(),
                    new_location: new_location.clone(),
                    reason,
                    timestamp: Instant::now(),
                    duration_ms,
                };
                let metrics: Arc<RelocationMetrics> = Arc::clone(&self.metrics);
                let history: Arc<Mutex<VecDeque<RelocationEvent>>> = Arc::clone(&self.history);
                let duration_ms: u64 = duration_ms;
                let event: RelocationEvent = event.clone();
                metrics.record_relocation(duration_ms, true).await;
                let mut h: tokio::sync::MutexGuard<'_, VecDeque<RelocationEvent>> =
                    history.lock().await;
                h.push_back(event.clone());
                while h.len() > MAX_HISTORY {
                    h.pop_front();
                }
                tracing::info!(
                    "? Node {} relocated to {}:{}",
                    id,
                    new_location.address,
                    new_location.port
                );

                Ok((new_location, event))
            }
            Err(error) => {
                if error.downcast_ref::<TrafficAbortError>().is_some() {
                    if let Some(mut n) = self.nodes.get_mut(&id) {
                        if n.generation == generation && n.status == RelocationStatus::Relocating {
                            n.relocation_attempt_count =
                                n.relocation_attempt_count.saturating_sub(1);
                        }
                    }
                }
                drop(guard);
                drop(target_guard);
                drop(rate_slot_guard);
                let duration_ms: u64 = start.elapsed().as_millis() as u64;
                self.metrics.record_relocation(duration_ms, false).await;
                Err(error)
            }
        }
    }

    async fn reserve_rate_slot(&self) -> Result<RateSlotGuard> {
        enum ReserveResult {
            Rejected,
            Accepted(u64),
        }
        let result: ReserveResult = {
            let mut window: std::sync::MutexGuard<'_, VecDeque<(u64, Instant)>> =
                self.relocation_window.lock().unwrap_or_else(
                    |e: std::sync::PoisonError<
                        std::sync::MutexGuard<'_, VecDeque<(u64, Instant)>>,
                    >| e.into_inner(),
                );
            let now: Instant = Instant::now();
            while window
                .front()
                .map(|(_, t)| now.duration_since(*t) > Duration::from_secs(RELOCATION_WINDOW_SECS))
                .unwrap_or(false)
            {
                window.pop_front();
            }
            if window.len() >= self.config.max_relocations_per_minute as usize {
                ReserveResult::Rejected
            } else {
                let id: u64 = self.rate_slot_seq.fetch_add(1, Ordering::SeqCst);
                window.push_back((id, now));
                ReserveResult::Accepted(id)
            }
        };
        match result {
            ReserveResult::Rejected => {
                self.metrics.record_rate_limit_rejected().await;
                Err(anyhow!(
                    "Relocation rate limit exceeded ({}/min)",
                    self.config.max_relocations_per_minute
                ))
            }
            ReserveResult::Accepted(id) => Ok(RateSlotGuard {
                relocation_window: Arc::clone(&self.relocation_window),
                slot_id: id,
                committed: AtomicBool::new(false),
            }),
        }
    }

    pub async fn check_target_application_health(
        &self,
        location: &Location,
        addr_str: &str,
        deadline: Instant,
    ) -> bool {
        self.http3_ws_health_check(location, addr_str, deadline)
            .await
    }

    async fn http3_ws_health_check(
        &self,
        location: &Location,
        addr_str: &str,
        deadline: Instant,
    ) -> bool {
        let op_deadline: Instant =
            deadline.min(Instant::now() + Duration::from_secs(HEALTH_CHECK_TIMEOUT_SECS));
        let healthy: bool = (async {
            let addrs: Vec<SocketAddr> =
                match tokio::time::timeout_at(tokio::time::Instant::from_std(op_deadline), async {
                    tokio::net::lookup_host(addr_str).await
                })
                .await
                {
                    Ok(Ok(addrs)) => addrs.collect(),
                    _ => return false,
                };
            if addrs.is_empty() {
                return false;
            }
            let num_addrs: usize = addrs.len();
            for (idx, addr) in addrs.into_iter().enumerate() {
                let remaining_addrs: usize = num_addrs.saturating_sub(idx);
                let now: Instant = Instant::now();
                if now >= op_deadline {
                    break;
                }
                let remaining_time: Duration = op_deadline.saturating_duration_since(now);
                let per_addr: Duration = remaining_time / remaining_addrs as u32;
                let addr_deadline: Instant = (now + per_addr).min(op_deadline);
                if self
                    .http3_ws_health_check_addr(location, addr, addr_deadline)
                    .await
                {
                    return true;
                }
            }
            false
        })
        .await;
        (*self.metrics).record_health_check(healthy).await;
        healthy
    }

    async fn http3_ws_health_check_addr(
        &self,
        location: &Location,
        addr: SocketAddr,
        op_deadline: Instant,
    ) -> bool {
        let endpoints: Arc<QuicEndpoints> = Arc::clone(&self.quic_endpoint);
        let endpoint: &Endpoint = if addr.is_ipv6() {
            endpoints.fallback.as_ref().unwrap_or(&endpoints.primary)
        } else {
            &endpoints.primary
        };
        let server_name: String =
            if location.address.starts_with('[') && location.address.ends_with(']') {
                location.address[1..location.address.len() - 1].to_string()
            } else {
                location.address.clone()
            };
        let connecting: quinn::Connecting = match endpoint.connect(addr, &server_name) {
            Ok(c) => c,
            Err(_) => return false,
        };
        let conn: quinn::Connection =
            match tokio::time::timeout_at(tokio::time::Instant::from_std(op_deadline), connecting)
                .await
            {
                Ok(Ok(c)) => c,
                _ => return false,
            };

        let h3_conn: Connection = Connection::new(conn);

        let (mut driver, mut send_request): (
            h3::client::Connection<Connection, Bytes>,
            h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>,
        ) = match tokio::time::timeout_at(
            tokio::time::Instant::from_std(op_deadline),
            builder().enable_extended_connect(true).build(h3_conn),
        )
        .await
        {
            Ok(Ok((d, s))) => (d, s),
            _ => return false,
        };

        let _driver: H3Driver = H3Driver(tokio::spawn(async move {
            let _ = futures_util::future::poll_fn(|cx: &mut std::task::Context<'_>| {
                driver.poll_close(cx)
            })
            .await;
        }));
        let authority: String =
            if location.address.contains(':') && !location.address.starts_with('[') {
                format!("[{}]:{}", location.address, location.port)
            } else {
                format!("{}:{}", location.address, location.port)
            };
        let path: &str = match location.ws_path.as_deref() {
            Some(p) if p.starts_with('/') => p,
            _ => "/",
        };
        let req_uri: String = format!("https://{}{}", authority, path);
        let req: Request<()> = match Request::builder()
            .method(Method::CONNECT)
            .uri(req_uri)
            .header("Sec-WebSocket-Version", WS_SEC_VERSION)
            .body(())
        {
            Ok(r) => r,
            Err(_) => return false,
        };

        let mut stream: h3::client::RequestStream<_, Bytes> = match tokio::time::timeout_at(
            tokio::time::Instant::from_std(op_deadline),
            send_request.send_request(req),
        )
        .await
        {
            Ok(Ok(s)) => s,
            _ => return false,
        };

        let response: http::Response<()> = match tokio::time::timeout_at(
            tokio::time::Instant::from_std(op_deadline),
            stream.recv_response(),
        )
        .await
        {
            Ok(Ok(r)) => r,
            _ => return false,
        };
        if response.status() != StatusCode::OK {
            return false;
        }
        let nonce_bytes: [u8; 16] = rand::rng().random();
        let nonce_hex: String = hex::encode(nonce_bytes);
        let payload: Bytes = encode_ws_frame(nonce_hex.as_bytes(), WS_OPCODE_TEXT, true, true);
        let send_result: Result<Result<(), _>, _> = tokio::time::timeout_at(
            tokio::time::Instant::from_std(op_deadline),
            stream.send_data(payload),
        )
        .await;
        let Ok(send_result) = send_result else {
            return false;
        };
        if send_result.is_err() {
            return false;
        }

        let mut frag_state: WsFragmentState = WsFragmentState::default();
        let message_result: Result<Option<(Bytes, u8)>, anyhow::Error> =
            recv_ws_message(&mut stream, op_deadline, &mut frag_state, &self.metrics).await;
        let Ok(Some((message, opcode))) = message_result else {
            return false;
        };
        if opcode != WS_OPCODE_TEXT {
            return false;
        }
        if std::str::from_utf8(&message).is_err() {
            return false;
        }
        message.as_ref() == nonce_hex.as_bytes()
    }

    async fn generate_healthy_location(
        &self,
        exclude: Option<Uuid>,
        node_id: Option<Uuid>,
        expected_generation: Option<u64>,
        deadline: Instant,
    ) -> Result<(Location, Uuid, TargetReservationGuard)> {
        let targets: Vec<(Uuid, RelocationTarget)> = {
            self.targets
                .iter()
                .map(
                    |entry: dashmap::mapref::multiple::RefMulti<'_, Uuid, RelocationTarget>| {
                        (*entry.key(), entry.value().clone())
                    },
                )
                .collect()
        };
        if targets.is_empty() {
            return Err(anyhow!("No relocation targets available"));
        }
        let candidates: Vec<(Uuid, RelocationTarget)> = {
            let mut rng: rand::prelude::ThreadRng = rng();
            let mut c: Vec<(Uuid, RelocationTarget)> = targets
                .into_iter()
                .filter(|(id, t)| {
                    exclude != Some(*id)
                        && t.active_connections < t.max_connections
                        && t.reserved_connections
                            < t.max_connections.saturating_sub(t.active_connections)
                })
                .collect();
            if c.is_empty() {
                return Err(anyhow!("No relocation targets with available capacity"));
            }
            c.shuffle(&mut rng);
            c
        };

        for candidate in candidates.iter() {
            if Instant::now() >= deadline {
                break;
            }
            if let (Some(nid), Some(expected_gen)) = (node_id, expected_generation) {
                let stale: bool = self
                    .nodes
                    .get(&nid)
                    .map(|n: dashmap::mapref::one::Ref<'_, Uuid, RelocatableNode>| {
                        n.generation != expected_gen || n.status != RelocationStatus::Relocating
                    })
                    .unwrap_or(true);
                if stale {
                    return Err(anyhow!("Stale relocation for node {}", nid));
                }
            }
            let (target_id, target) = candidate;
            let location: Location = target.location.clone();
            let reserved: bool = {
                if let Some(mut t) = self.targets.get_mut(target_id) {
                    let free: u32 = t
                        .max_connections
                        .saturating_sub(t.active_connections)
                        .saturating_sub(t.reserved_connections);
                    if free > 0 {
                        t.reserved_connections = t.reserved_connections.saturating_add(1);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if !reserved {
                continue;
            }
            let target_guard: TargetReservationGuard = TargetReservationGuard {
                targets: Arc::clone(&self.targets),
                target_id: *target_id,
                armed: AtomicBool::new(false),
                committed: AtomicBool::new(false),
            };
            target_guard.armed.store(true, Ordering::SeqCst);
            let addr_str: String = if location.address.starts_with('[') {
                format!("{}:{}", location.address, location.port)
            } else if location.address.contains(':') {
                format!("[{}]:{}", location.address, location.port)
            } else {
                format!("{}:{}", location.address, location.port)
            };
            let healthy: bool = self
                .check_target_application_health(&location, &addr_str, deadline)
                .await;
            if !healthy {
                drop(target_guard);
                continue;
            }
            return Ok((location, *target_id, target_guard));
        }

        Err(anyhow!(
            "No healthy relocation target available among {} candidates",
            candidates.len()
        ))
    }

    pub async fn detect_and_relocate(&self) -> Result<Vec<RelocationEvent>> {
        let candidates: Vec<(Uuid, RelocatableNode, Location, u64)> = {
            self.nodes
                .iter_mut()
                .filter_map(
                    |mut n: dashmap::mapref::multiple::RefMutMulti<'_, Uuid, RelocatableNode>| {
                        if !matches!(
                            n.status,
                            RelocationStatus::Active | RelocationStatus::Relocated
                        ) {
                            return None;
                        }
                        n.health_check_epoch = n.health_check_epoch.wrapping_add(1);
                        let id: Uuid = *n.key();
                        let epoch: u64 = n.health_check_epoch;
                        let snapshot: RelocatableNode = n.value().clone();
                        let old_location: Location = snapshot.location.clone();
                        Some((id, snapshot, old_location, epoch))
                    },
                )
                .collect()
        };
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let results: Vec<(Uuid, u64, u64, Location, bool)> = stream::iter(candidates)
            .map(|(id, node, old_location, epoch)| async move {
                let killed: bool = self.check_if_killed(&node, epoch).await;
                (id, node.generation, epoch, old_location, killed)
            })
            .buffer_unordered(HEALTH_CHECK_CONCURRENCY)
            .collect()
            .await;
        let mut events: Vec<RelocationEvent> = Vec::new();
        for (id, snapshot_generation, epoch, _old_location, is_killed) in results {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            if is_killed {
                match self
                    .relocate_node(
                        id,
                        RelocationReason::KillDetected,
                        Some(snapshot_generation),
                        Some(epoch),
                    )
                    .await
                {
                    Ok((_new_location, event)) => {
                        events.push(event);
                    }
                    Err(e) => {
                        tracing::warn!("Failed to relocate {}: {}", id, e);
                    }
                }
            }
        }
        Ok(events)
    }

    pub async fn recover_stuck_relocations(&self) {
        let stuck_candidates: Vec<Uuid> = {
            self.nodes
                .iter()
                .filter(
                    |n: &dashmap::mapref::multiple::RefMulti<'_, Uuid, RelocatableNode>| {
                        n.value().status == RelocationStatus::Relocating
                    },
                )
                .map(|n: dashmap::mapref::multiple::RefMulti<'_, Uuid, RelocatableNode>| *n.key())
                .collect()
        };

        for id in stuck_candidates {
            if let Some(mut n) = self.nodes.get_mut(&id) {
                let is_stuck: bool = n.status == RelocationStatus::Relocating
                    && n.relocating_at.is_some_and(|at: Instant| {
                        at.elapsed() >= Duration::from_secs(STUCK_RELOCATING_SECS)
                    });
                if is_stuck {
                    let prev_status: RelocationStatus = n
                        .previous_status_before_relocation
                        .clone()
                        .unwrap_or(RelocationStatus::Active);
                    n.status = prev_status;
                    n.relocating_at = None;
                    n.previous_status_before_relocation = None;
                    n.generation = n.generation.wrapping_add(1);
                    tracing::warn!(
                        "?? Recovered stuck relocation for node {} (generation bumped to {})",
                        id,
                        n.generation
                    );
                }
            }
        }
    }

    async fn check_if_killed(&self, node: &RelocatableNode, epoch: u64) -> bool {
        let addr: String = if node.location.address.starts_with('[') {
            format!("{}:{}", node.location.address, node.location.port)
        } else if node.location.address.contains(':') {
            format!("[{}]:{}", node.location.address, node.location.port)
        } else {
            format!("{}:{}", node.location.address, node.location.port)
        };

        let deadline: Instant = Instant::now() + Duration::from_secs(RELOCATION_DEADLINE_SECS);
        let healthy: bool = self
            .check_target_application_health(&node.location, &addr, deadline)
            .await;

        if healthy {
            self.reset_kill_count(node.id, node.generation, epoch).await;
            false
        } else {
            let result: KillCheckResult = self
                .increment_kill_count(node.id, node.generation, epoch)
                .await;
            if result.newly_detected {
                self.record_kill().await;
            }
            result.threshold_reached
        }
    }

    async fn reset_kill_count(&self, node_id: Uuid, snapshot_generation: u64, epoch: u64) {
        if let Some(mut node) = self.nodes.get_mut(&node_id) {
            if node.generation == snapshot_generation && node.health_check_epoch == epoch {
                node.kill_count = 0;
            }
        }
    }

    async fn increment_kill_count(
        &self,
        node_id: Uuid,
        snapshot_generation: u64,
        epoch: u64,
    ) -> KillCheckResult {
        if let Some(mut node) = self.nodes.get_mut(&node_id) {
            if node.generation == snapshot_generation && node.health_check_epoch == epoch {
                let was_below: bool = node.kill_count < node.kill_threshold;
                node.kill_count = node.kill_count.saturating_add(1);
                let threshold_reached: bool = node.kill_count >= node.kill_threshold;
                return KillCheckResult {
                    threshold_reached,
                    newly_detected: was_below && threshold_reached,
                };
            }
        }
        KillCheckResult {
            threshold_reached: false,
            newly_detected: false,
        }
    }

    fn can_relocate(node: &RelocatableNode, config: &RelocationConfig) -> bool {
        let lifetime: u64 = node.created_at.elapsed().as_secs();
        if lifetime < config.min_lifetime_seconds {
            return false;
        }
        if let Some(last_relocation) = node.last_relocation_at {
            if last_relocation.elapsed() < config.relocation_cooldown {
                return false;
            }
        }
        if node.last_traffic_at.elapsed() < config.relocation_cooldown {
            return false;
        }
        if node.relocation_attempt_count >= config.max_attempts {
            return false;
        }
        true
    }

    pub async fn start_watcher(self: &Arc<Self>) {
        let mut state: tokio::sync::MutexGuard<'_, WatcherState> = self.watcher_state.lock().await;
        {
            let mut watcher: std::sync::MutexGuard<'_, Option<JoinHandle<()>>> =
                self.watcher_handle.lock().unwrap_or_else(
                    |e: std::sync::PoisonError<
                        std::sync::MutexGuard<'_, Option<JoinHandle<()>>>,
                    >| e.into_inner(),
                );
            let finished: bool = watcher
                .as_ref()
                .map(|h: &JoinHandle<()>| h.is_finished())
                .unwrap_or(false);
            if finished {
                *watcher = None;
                if matches!(*state, WatcherState::Running) {
                    *state = WatcherState::Stopped;
                }
            }
        }
        match *state {
            WatcherState::Running | WatcherState::Stopping => {
                tracing::warn!("Watcher already running or stopping");
                return;
            }
            WatcherState::Stopped => {
                *state = WatcherState::Running;
            }
        }
        let _ = self.shutdown_tx.send_replace(false);
        self.shutdown.store(false, Ordering::SeqCst);
        let mut shutdown_rx: watch::Receiver<bool> = self.shutdown_tx.subscribe();
        let weak: std::sync::Weak<RelocationManager> = Arc::downgrade(self);
        let handle: JoinHandle<()> = tokio::spawn(async move {
            let mut interval: tokio::time::Interval =
                tokio::time::interval(Duration::from_secs(15));
            loop {
                tokio::select! {
                    _ = interval.tick() => {}
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
                let mgr: Arc<RelocationManager> = match weak.upgrade() {
                    Some(m) => m,
                    None => break,
                };
                if mgr.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let _ = mgr.recover_stuck_relocations().await;
                let _ = mgr.detect_and_relocate().await;
                drop(mgr);
            }
            tracing::info!("Relocation watcher stopped");
        });
        {
            let mut watcher: std::sync::MutexGuard<'_, Option<JoinHandle<()>>> =
                self.watcher_handle.lock().unwrap_or_else(
                    |e: std::sync::PoisonError<
                        std::sync::MutexGuard<'_, Option<JoinHandle<()>>>,
                    >| e.into_inner(),
                );
            *watcher = Some(handle);
        }
    }

    pub async fn shutdown(&self) {
        tracing::info!("Shutting down relocation manager...");
        let mut state: tokio::sync::MutexGuard<'_, WatcherState> = self.watcher_state.lock().await;
        match *state {
            WatcherState::Stopped => return,
            WatcherState::Stopping => {
                let notified: tokio::sync::futures::Notified<'_> = self.shutdown_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                drop(state);
                notified.await;
                return;
            }
            WatcherState::Running => {
                *state = WatcherState::Stopping;
            }
        }
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = self.shutdown_tx.send(true);
        let handle: Option<JoinHandle<()>> = self
            .watcher_handle
            .lock()
            .unwrap_or_else(
                |e: std::sync::PoisonError<std::sync::MutexGuard<'_, Option<JoinHandle<()>>>>| {
                    e.into_inner()
                },
            )
            .take();
        let mgr: RelocationManager = self.clone();

        let notified: tokio::sync::futures::Notified<'_> = self.shutdown_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        tokio::spawn(async move {
            if let Some(h) = handle {
                let _ = h.await;
            }
            let mut s: tokio::sync::MutexGuard<'_, WatcherState> = mgr.watcher_state.lock().await;
            *s = WatcherState::Stopped;
            drop(s);
            mgr.shutdown_notify.notify_waiters();
        });
        drop(state);
        notified.await;
    }

    pub async fn get_relocation_stats(&self) -> RelocationStats {
        let inner: tokio::sync::MutexGuard<'_, RelocationMetricsInner> =
            self.metrics.inner.lock().await;
        let total: u64 = inner.total_relocations;
        let successful: u64 = inner.successful_relocations;
        let failed: u64 = inner.failed_relocations;
        let avg_time: f64 = if inner.avg_relocation_time.is_empty() {
            0.0
        } else {
            inner.avg_relocation_time.iter().sum::<u64>() as f64
                / inner.avg_relocation_time.len() as f64
        };
        drop(inner);

        let pending: u32 = self
            .nodes
            .iter()
            .filter(
                |n: &dashmap::mapref::multiple::RefMulti<'_, Uuid, RelocatableNode>| {
                    matches!(
                        n.value().status,
                        RelocationStatus::Relocating | RelocationStatus::Pending
                    )
                },
            )
            .count() as u32;
        let active: u32 = self
            .nodes
            .iter()
            .filter(
                |n: &dashmap::mapref::multiple::RefMulti<'_, Uuid, RelocatableNode>| {
                    matches!(
                        n.value().status,
                        RelocationStatus::Active | RelocationStatus::Relocated
                    )
                },
            )
            .count() as u32;
        self.update_active_nodes(active).await;
        self.update_pending_relocations(pending).await;

        RelocationStats {
            total_relocations: total,
            successful_relocations: successful,
            failed_relocations: failed,
            avg_relocation_time_ms: avg_time,
            active_nodes: active,
            pending_relocations: pending,
        }
    }

    pub async fn record_kill(&self) {
        self.metrics.record_kill().await;
    }

    pub async fn update_active_nodes(&self, count: u32) {
        self.metrics.update_active_nodes(count).await;
    }

    pub async fn update_pending_relocations(&self, count: u32) {
        self.metrics.update_pending_relocations(count).await;
    }

    pub async fn mark_dead(&self, id: Uuid) -> Result<()> {
        if let Some(mut node) = self.nodes.get_mut(&id) {
            node.generation = node.generation.wrapping_add(1);
            node.status = RelocationStatus::Dead;
            node.relocating_at = None;
            node.previous_status_before_relocation = None;
            node.relocation_attempt_count = 0;
            node.kill_count = 0;
            node.last_traffic_at = Instant::now();
            let tid: Option<Uuid> = node.current_target_id.take();
            if let Some(tid) = tid {
                if let Some(mut t) = self.targets.get_mut(&tid) {
                    if t.active_connections == 0 {
                        tracing::error!(
                            "Target {} capacity invariant violated: active_connections == 0",
                            tid
                        );
                    } else {
                        t.active_connections -= 1;
                    }
                }
            }

            Ok(())
        } else {
            Err(anyhow!("Node {} not found", id))
        }
    }

    pub async fn node_kill_threshold(&self, id: Uuid) -> Option<u32> {
        self.nodes
            .get(&id)
            .map(|n: dashmap::mapref::one::Ref<'_, Uuid, RelocatableNode>| n.kill_threshold)
    }

    pub async fn get_last_event(&self) -> Option<RelocationEvent> {
        let history: tokio::sync::MutexGuard<'_, VecDeque<RelocationEvent>> =
            self.history.lock().await;
        history.back().cloned()
    }
}

impl Clone for RelocationManager {
    fn clone(&self) -> Self {
        Self {
            nodes: Arc::clone(&self.nodes),
            history: Arc::clone(&self.history),
            config: Arc::clone(&self.config),
            metrics: Arc::clone(&self.metrics),
            targets: Arc::clone(&self.targets),
            relocation_window: Arc::clone(&self.relocation_window),
            rate_slot_seq: Arc::clone(&self.rate_slot_seq),
            watcher_handle: Arc::clone(&self.watcher_handle),
            watcher_state: Arc::clone(&self.watcher_state),
            shutdown_notify: Arc::clone(&self.shutdown_notify),
            shutdown: Arc::clone(&self.shutdown),
            shutdown_tx: self.shutdown_tx.clone(),
            quic_endpoint: Arc::clone(&self.quic_endpoint),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RelocationStats {
    pub total_relocations: u64,
    pub successful_relocations: u64,
    pub failed_relocations: u64,
    pub avg_relocation_time_ms: f64,
    pub active_nodes: u32,
    pub pending_relocations: u32,
}

impl Default for RelocationStats {
    fn default() -> Self {
        Self {
            total_relocations: 0,
            successful_relocations: 0,
            failed_relocations: 0,
            avg_relocation_time_ms: 0.0,
            active_nodes: 0,
            pending_relocations: 0,
        }
    }
}
