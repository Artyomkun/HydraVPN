use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_RPS_WINDOW: Duration = Duration::from_secs(5);
const BUCKET_GRANULARITY: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct MetricsCollector {
    inner: Arc<MetricsInner>,
}

struct MetricsInner {
    connections: AtomicUsize,
    active_nodes: AtomicUsize,
    killed_nodes: AtomicUsize,
    total_requests: AtomicU64,
    avg_latency: AtomicU64,
    bytes_sent: AtomicU64,
    bytes_received: AtomicU64,
    request_window: Mutex<SlidingWindow>,
    real_nodes: AtomicUsize,
    decoy_nodes: AtomicUsize,
}

impl MetricsCollector {
    pub async fn new() -> Self {
        Self::default()
    }

    pub async fn increment_connections(&self) {
        self.inner.connections.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn decrement_connections(&self) {
        let _ = self.inner.connections.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |curr: usize| Some(curr.saturating_sub(1)),
        );
    }

    pub async fn get_connections(&self) -> usize {
        self.inner.connections.load(Ordering::Acquire)
    }

    pub async fn set_connections(&self, n: usize) {
        self.inner.connections.store(n, Ordering::Release);
    }

    pub async fn increment_requests(&self) {
        self.inner.total_requests.fetch_add(1, Ordering::Relaxed);
        let mut window: std::sync::MutexGuard<'_, SlidingWindow> = self.inner.request_window.lock().unwrap_or_else(|e: std::sync::PoisonError<std::sync::MutexGuard<'_, SlidingWindow>>| e.into_inner());
        window.add(1);
    }

    pub async fn increment_killed_nodes(&self) {
        self.inner.killed_nodes.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn get_active_nodes(&self) -> usize {
        self.inner.active_nodes.load(Ordering::Acquire)
    }

    pub async fn get_real_nodes(&self) -> usize {
        self.inner.real_nodes.load(Ordering::Acquire)
    }

    pub async fn get_decoy_nodes(&self) -> usize {
        self.inner.decoy_nodes.load(Ordering::Acquire)
    }

    pub async fn get_avg_latency(&self) -> u64 {
        self.inner.avg_latency.load(Ordering::Acquire)
    }

    pub async fn get_bytes_sent(&self) -> u64 {
        self.inner.bytes_sent.load(Ordering::Acquire)
    }

    pub async fn get_bytes_received(&self) -> u64 {
        self.inner.bytes_received.load(Ordering::Acquire)
    }

    pub async fn get_killed_nodes(&self) -> usize {
        self.inner.killed_nodes.load(Ordering::Acquire)
    }

    pub async fn get_total_requests(&self) -> u64 {
        self.inner.total_requests.load(Ordering::Acquire)
    }

    pub async fn record_latency(&self, latency_us: u64) {
        let _ = self.inner.avg_latency.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |old: u64| {
                let next: u64 = if old == 0 {
                    latency_us
                } else {
                    (old as f64 * 0.9 + latency_us as f64 * 0.1).round() as u64
                };
                Some(next)
            },
        );
    }

    pub async fn calculate_rps(&self) -> u64 {
        let mut window: std::sync::MutexGuard<'_, SlidingWindow> = self.inner.request_window.lock().unwrap_or_else(|e: std::sync::PoisonError<std::sync::MutexGuard<'_, SlidingWindow>>| e.into_inner());
        let secs: u64 = window.duration.as_secs().max(1);
        window.total() / secs
    }

    pub async fn record_traffic(&self, sent: u64, received: u64) {
        self.inner.bytes_sent.fetch_add(sent, Ordering::Relaxed);
        self.inner.bytes_received.fetch_add(received, Ordering::Relaxed);
    }

    pub async fn update_nodes(&self, real: usize, decoy: usize) {
        self.inner.real_nodes.store(real, Ordering::Release);
        self.inner.decoy_nodes.store(decoy, Ordering::Release);
        self.inner.active_nodes.store(real.saturating_add(decoy), Ordering::Release);
    }
}

impl Default for MetricsCollector {
    fn default() -> Self {
        Self {
            inner: Arc::new(MetricsInner {
                connections: AtomicUsize::new(0),
                active_nodes: AtomicUsize::new(0),
                killed_nodes: AtomicUsize::new(0),
                total_requests: AtomicU64::new(0),
                avg_latency: AtomicU64::new(0),
                bytes_sent: AtomicU64::new(0),
                bytes_received: AtomicU64::new(0),
                request_window: Mutex::new(SlidingWindow::new(DEFAULT_RPS_WINDOW)),
                real_nodes: AtomicUsize::new(0),
                decoy_nodes: AtomicUsize::new(0),
            }),
        }
    }
}

pub struct SlidingWindow {
    window: VecDeque<(Instant, u64)>,
    duration: Duration,
}

impl SlidingWindow {
    pub fn new(duration: Duration) -> Self {
        Self {
            window: VecDeque::new(),
            duration,
        }
    }

    pub fn add(&mut self, count: u64) {
        let now = Instant::now();
        if let Some((last_time, last_count)) = self.window.back_mut() {
            if now.duration_since(*last_time) < BUCKET_GRANULARITY {
                *last_count = last_count.saturating_add(count);
                self.cleanup(now);
                return;
            }
        }
        self.window.push_back((now, count));
        self.cleanup(now);
    }

    pub fn total(&mut self) -> u64 {
        let now = Instant::now();
        self.cleanup(now);
        self.window.iter().map(|(_, c)| *c).sum()
    }

    fn cleanup(&mut self, now: Instant) {
        while let Some(&(time, _)) = self.window.front() {
            if now.duration_since(time) > self.duration {
                self.window.pop_front();
            } else {
                break;
            }
        }
    }
}