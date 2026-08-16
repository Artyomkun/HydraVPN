use std::sync::atomic::{AtomicUsize, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use std::collections::VecDeque;

#[derive(Clone)]
pub struct MetricsCollector {
    connections: Arc<AtomicUsize>,
    active_nodes: Arc<AtomicUsize>,
    killed_nodes: Arc<AtomicUsize>,
    total_requests: Arc<AtomicU64>,
    avg_latency: Arc<AtomicU64>,
    bytes_sent: Arc<AtomicU64>,
    bytes_received: Arc<AtomicU64>,
    request_window: Arc<Mutex<SlidingWindow>>,
    real_nodes: Arc<AtomicUsize>,
    decoy_nodes: Arc<AtomicUsize>,
}

impl MetricsCollector {
    pub fn new() -> Self {
        Self {
            connections: Arc::new(AtomicUsize::new(0)),
            active_nodes: Arc::new(AtomicUsize::new(0)),
            killed_nodes: Arc::new(AtomicUsize::new(0)),
            total_requests: Arc::new(AtomicU64::new(0)),
            avg_latency: Arc::new(AtomicU64::new(0)),
            bytes_sent: Arc::new(AtomicU64::new(0)),
            bytes_received: Arc::new(AtomicU64::new(0)),
            request_window: Arc::new(Mutex::new(SlidingWindow::new(Duration::from_secs(5)))),
            real_nodes: Arc::new(AtomicUsize::new(0)),
            decoy_nodes: Arc::new(AtomicUsize::new(0)),
        }
    }
    
    pub fn increment_connections(&self) {
        self.connections.fetch_add(1, Ordering::Relaxed);
    }
    
    pub fn decrement_connections(&self) {
        self.connections.fetch_sub(1, Ordering::Relaxed);
    }
    
    pub fn get_connections(&self) -> usize {
        self.connections.load(Ordering::Acquire)
    }
    
    pub fn increment_requests(&self) {
        self.total_requests.fetch_add(1, Ordering::Relaxed);
        let mut window: tokio::sync::MutexGuard<'_, SlidingWindow> = self.request_window.try_lock().unwrap();
        window.add(1);
    }
    
    pub fn calculate_rps(&self) -> u64 {
        let mut window: tokio::sync::MutexGuard<'_, SlidingWindow> = self.request_window.try_lock().unwrap();
        window.total() / 5
    }
    
    pub fn record_latency(&self, latency_us: u64) {
        let old: u64 = self.avg_latency.load(Ordering::Acquire);
        let new: u64 = (old as f64 * 0.9 + latency_us as f64 * 0.1) as u64;
        self.avg_latency.store(new, Ordering::Release);
    }
    
    pub fn record_traffic(&self, sent: u64, received: u64) {
        self.bytes_sent.fetch_add(sent, Ordering::Relaxed);
        self.bytes_received.fetch_add(received, Ordering::Relaxed);
    }
    
    pub fn update_nodes(&self, real: usize, decoy: usize) {
        self.real_nodes.store(real, Ordering::Release);
        self.decoy_nodes.store(decoy, Ordering::Release);
        self.active_nodes.fetch_add(real + decoy, Ordering::Relaxed);
    }
}

struct SlidingWindow {
    window: VecDeque<(Instant, u64)>,
    duration: Duration,
}

impl SlidingWindow {
    fn new(duration: Duration) -> Self {
        Self { window: VecDeque::new(), duration }
    }
    
    fn add(&mut self, count: u64) {
        let now: Instant = Instant::now();
        self.window.push_back((now, count));
        self.cleanup(now);
    }
    
    fn total(&mut self) -> u64 {
        let now: Instant = Instant::now();
        self.cleanup(now);
        self.window.iter().map(|(_, c)| c).sum()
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