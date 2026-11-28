use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{RwLock, watch};

#[derive(Debug, Clone)]
pub struct GpuMetrics {
    pub device_id: u32,
    pub utilization: f32,
    pub memory_usage: f32,
    pub temperature_celsius: f32,
    pub power_usage_ratio: f32,
    pub queue_depth: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SystemMetrics {
    pub cpu_load: f32,
    pub memory_usage: f32,
    pub current_connections: usize,
    pub max_connections: usize,
    pub gpu_metrics: Vec<GpuMetrics>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TelemetryError {
    #[error("telemetry provider unavailable: {0}")]
    ProviderUnavailable(String),

    #[error("telemetry I/O error: {0}")]
    Io(String),

    #[error("telemetry parse error: {0}")]
    Parse(String),

    #[error("unsupported telemetry source: {0}")]
    Unsupported(String),

    #[error("telemetry error: {0}")]
    Unknown(#[from] String),
}

#[async_trait]
pub trait TelemetryProvider: Send + Sync + 'static {
    async fn collect(&self) -> Result<SystemMetrics, TelemetryError>;
}

pub struct NoopGpuTelemetry;

#[async_trait]
impl TelemetryProvider for NoopGpuTelemetry {
    async fn collect(&self) -> Result<SystemMetrics, TelemetryError> {
        Err(TelemetryError::ProviderUnavailable(
            "noop telemetry provider: no real metrics source".into(),
        ))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionAction {
    Accept,
    Throttle {
        delay: Duration,
    },
    Reject {
        reason: String,
        retry_after: Duration,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum GpuWorkloadAction {
    UseDevice { device_id: u32 },
    Throttle { device_id: u32, delay: Duration },
    FallbackToCpu { reason: String },
}

#[derive(Debug, Clone)]
pub struct BackpressureDecision {
    pub connection: ConnectionAction,
    pub gpu: GpuWorkloadAction,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GpuBackpressureConfig {
    pub utilization_threshold: f32,
    pub memory_threshold: f32,
    pub temperature_threshold: f32,
    pub power_threshold: f32,
    pub max_queue_depth: usize,
    pub throttle_delay: Duration,
}

impl GpuBackpressureConfig {
    pub async fn validate(&self) -> Result<(), TelemetryError> {
        for (name, val) in [
            ("gpu.utilization_threshold", self.utilization_threshold),
            ("gpu.memory_threshold", self.memory_threshold),
            ("gpu.power_threshold", self.power_threshold),
        ] {
            if !val.is_finite() || !(0.0..=1.0).contains(&val) {
                return Err(TelemetryError::Unknown(format!(
                    "{} must be in [0.0, 1.0], got {}",
                    name, val
                )));
            }
        }
        if !self.temperature_threshold.is_finite() || self.temperature_threshold <= 0.0 {
            return Err(TelemetryError::Unknown(
                "gpu.temperature_threshold must be > 0".to_string(),
            ));
        }
        if self.throttle_delay == Duration::ZERO {
            return Err(TelemetryError::Unknown(
                "gpu.throttle_delay must be > 0".to_string(),
            ));
        }
        if self.max_queue_depth == 0 {
            return Err(TelemetryError::Unknown(
                "gpu.max_queue_depth must be > 0".to_string(),
            ));
        }
        Ok(())
    }
}

impl Default for GpuBackpressureConfig {
    fn default() -> Self {
        Self {
            utilization_threshold: 0.85,
            memory_threshold: 0.90,
            temperature_threshold: 82.0,
            power_threshold: 0.95,
            max_queue_depth: 1024,
            throttle_delay: Duration::from_millis(20),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BackpressureConfig {
    pub cpu_threshold: f32,
    pub memory_threshold: f32,
    pub connection_threshold: f32,
    pub cooldown: Duration,
    pub throttle_delay: Duration,
    pub gpu: Option<GpuBackpressureConfig>,
}

impl BackpressureConfig {
    pub async fn validate(&self) -> Result<(), TelemetryError> {
        for (name, val) in [
            ("cpu_threshold", self.cpu_threshold),
            ("memory_threshold", self.memory_threshold),
            ("connection_threshold", self.connection_threshold),
        ] {
            if !val.is_finite() || !(0.0..=1.0).contains(&val) {
                return Err(TelemetryError::Unknown(format!(
                    "{} must be in [0.0, 1.0], got {}",
                    name, val
                )));
            }
        }
        if self.cooldown == Duration::ZERO || self.throttle_delay == Duration::ZERO {
            return Err(TelemetryError::Unknown(
                "cooldown and throttle_delay must be > 0".to_string(),
            ));
        }
        if let Some(gpu_cfg) = &self.gpu {
            gpu_cfg.validate().await?;
        }
        Ok(())
    }
}

impl Default for BackpressureConfig {
    fn default() -> Self {
        Self {
            cpu_threshold: 0.80,
            memory_threshold: 0.85,
            connection_threshold: 0.90,
            cooldown: Duration::from_secs(5),
            throttle_delay: Duration::from_millis(100),
            gpu: Some(GpuBackpressureConfig::default()),
        }
    }
}

pub struct GpuReservationGuard<'a> {
    manager: &'a BackpressureManager,
    device_id: u32,
}

impl<'a> Drop for GpuReservationGuard<'a> {
    fn drop(&mut self) {
        if let Ok(mut reserved) = self.manager.reserved_gpus.lock() {
            reserved.remove(&self.device_id);
        }
    }
}

pub struct BackpressureManager {
    config: BackpressureConfig,
    last_reject_at: RwLock<Option<Instant>>,
    decision_rx: watch::Receiver<BackpressureDecision>,
    reserved_gpus: Mutex<HashSet<u32>>,
    shutdown_tx: watch::Sender<bool>,
    shutdown_handle: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl BackpressureManager {
    pub async fn spawn_with_provider<P: TelemetryProvider>(
        config: BackpressureConfig,
        provider: Arc<P>,
        poll_interval: Duration,
    ) -> Result<Arc<Self>, TelemetryError> {
        config.validate().await?;
        if poll_interval == Duration::ZERO {
            return Err(TelemetryError::Unknown(
                "poll_interval must be > 0".to_string(),
            ));
        }

        let initial_decision: BackpressureDecision = BackpressureDecision {
            connection: ConnectionAction::Accept,
            gpu: GpuWorkloadAction::FallbackToCpu {
                reason: "Initializing telemetry".to_string(),
            },
            warnings: Vec::new(),
        };

        let (decision_tx, decision_rx) = watch::channel(initial_decision);
        let (shutdown_tx, _) = watch::channel(false);

        let manager: Arc<BackpressureManager> = Arc::new(Self {
            config,
            last_reject_at: RwLock::new(None),
            decision_rx,
            reserved_gpus: Mutex::new(HashSet::new()),
            shutdown_tx,
            shutdown_handle: Mutex::new(None),
        });

        let bg_manager: Arc<BackpressureManager> = Arc::clone(&manager);
        let mut shutdown_rx: watch::Receiver<bool> = manager.shutdown_tx.subscribe();
        let handle: tokio::task::JoinHandle<()> = tokio::spawn(async move {
            let mut interval: tokio::time::Interval = tokio::time::interval(poll_interval);
            'poll: loop {
                tokio::select! {
                    _ = interval.tick() => {
                        let decision = match tokio::select! {
                            res = provider.collect() => res,
                            _ = shutdown_rx.changed() => {
                                break 'poll;
                            }
                        } {
                            Ok(metrics) => {
                                let (decision, _guard) = bg_manager.evaluate(&metrics).await;
                                decision
                            }
                            Err(err) => BackpressureDecision {
                                connection: ConnectionAction::Reject {
                                    reason: format!("Telemetry error: {}", err),
                                    retry_after: bg_manager.config.cooldown,
                                },
                                gpu: GpuWorkloadAction::FallbackToCpu {
                                    reason: "Telemetry unavailable".to_string(),
                                },
                                warnings: Vec::new(),
                            },
                        };
                        let _ = decision_tx.send(decision);
                    }
                    _ = shutdown_rx.changed() => {
                        break;
                    }
                }
            }
        });

        *manager.shutdown_handle.lock().expect("shutdown_handle mutex poisoned") = Some(handle);

        Ok(manager)
    }

    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let mut guard: std::sync::MutexGuard<'_, Option<tokio::task::JoinHandle<()>>> = self.shutdown_handle.lock().expect("shutdown_handle mutex poisoned");
        if let Some(handle) = guard.take() {
            drop(guard);
            let _ = handle.await;
        }
    }

    pub fn reserve_gpu(&self, device_id: u32) -> bool {
        let mut reserved: std::sync::MutexGuard<'_, HashSet<u32>> = self.reserved_gpus.lock().expect("reserved_gpus mutex poisoned");
        if reserved.contains(&device_id) {
            false
        } else {
            reserved.insert(device_id);
            true
        }
    }

    pub fn release_gpu(&self, device_id: u32) {
        let mut reserved: std::sync::MutexGuard<'_, HashSet<u32>> = self.reserved_gpus.lock().expect("reserved_gpus mutex poisoned");
        reserved.remove(&device_id);
    }

    pub fn current_decision(&self) -> BackpressureDecision {
        self.decision_rx.borrow().clone()
    }

    pub async fn evaluate(
        &self,
        metrics: &SystemMetrics,
    ) -> (BackpressureDecision, Option<GpuReservationGuard<'_>>) {
        let mut warnings: Vec<String> = Vec::new();
        let connection: ConnectionAction = self.evaluate_connections(metrics, &mut warnings).await;
        let (gpu, guard): (GpuWorkloadAction, Option<GpuReservationGuard<'_>>) =
            self.evaluate_gpu(metrics, &mut warnings);

        let decision = BackpressureDecision {
            connection,
            gpu,
            warnings,
        };

        (decision, guard)
    }

    fn is_valid_ratio(v: f32) -> bool {
        v.is_finite() && (0.0..=1.0).contains(&v)
    }

    async fn evaluate_connections(
        &self,
        metrics: &SystemMetrics,
        warnings: &mut Vec<String>,
    ) -> ConnectionAction {
        if !Self::is_valid_ratio(metrics.cpu_load) || !Self::is_valid_ratio(metrics.memory_usage) {
            return ConnectionAction::Reject {
                reason: "Invalid host metrics".to_string(),
                retry_after: self.config.cooldown,
            };
        }

        let now: Instant = Instant::now();
        let mut guard: tokio::sync::RwLockWriteGuard<'_, Option<Instant>> = self.last_reject_at.write().await;
        if let Some(last) = *guard {
            let elapsed: Duration = now.duration_since(last);
            if elapsed < self.config.cooldown {
                return ConnectionAction::Reject {
                    reason: "Cooldown active".to_string(),
                    retry_after: self.config.cooldown.saturating_sub(elapsed),
                };
            }
        }

        let conn_ratio: f32 = if metrics.max_connections > 0 {
            metrics.current_connections as f32 / metrics.max_connections as f32
        } else if metrics.current_connections > 0 {
            1.0
        } else {
            0.0
        };

        if (metrics.max_connections > 0 && metrics.current_connections > metrics.max_connections) || metrics.cpu_load > self.config.cpu_threshold + 0.15 || metrics.memory_usage > self.config.memory_threshold + 0.10 || conn_ratio > self.config.connection_threshold + 0.08 {
            *guard = Some(now);
            return ConnectionAction::Reject {
                reason: "Host resources overloaded".to_string(),
                retry_after: self.config.cooldown,
            };
        }
        drop(guard);

        if metrics.cpu_load > self.config.cpu_threshold || metrics.memory_usage > self.config.memory_threshold || conn_ratio > self.config.connection_threshold {
            return ConnectionAction::Throttle {
                delay: self.config.throttle_delay,
            };
        }
        if metrics.cpu_load > self.config.cpu_threshold - 0.10 || metrics.memory_usage > self.config.memory_threshold - 0.15 || conn_ratio > self.config.connection_threshold - 0.05 {
            warnings.push("Host approaching resource limits".to_string());
        }

        ConnectionAction::Accept
    }

    fn evaluate_gpu(
        &self,
        metrics: &SystemMetrics,
        warnings: &mut Vec<String>,
    ) -> (GpuWorkloadAction, Option<GpuReservationGuard<'_>>) {
        let Some(gpu_cfg) = &self.config.gpu else {
            return (
                GpuWorkloadAction::FallbackToCpu {reason: "GPU offload disabled in config".to_string()},
                None,
            );
        };
        if metrics.gpu_metrics.is_empty() {
            return (
                GpuWorkloadAction::FallbackToCpu {reason: "No GPU devices available".to_string()},
                None,
            );
        }

        let mut best_ready: Option<&GpuMetrics> = None;
        let mut best_throttled: Option<&GpuMetrics> = None;

        let chosen: Option<(u32, GpuWorkloadAction)> = {
            let mut reserved: std::sync::MutexGuard<'_, HashSet<u32>> = self.reserved_gpus.lock().expect("reserved_gpus mutex poisoned");
            for gpu in &metrics.gpu_metrics {
                if reserved.contains(&gpu.device_id) {
                    continue;
                }
                let valid: bool = Self::is_valid_ratio(gpu.utilization)
                    && Self::is_valid_ratio(gpu.memory_usage)
                    && Self::is_valid_ratio(gpu.power_usage_ratio)
                    && gpu.temperature_celsius.is_finite()
                    && gpu.temperature_celsius >= 0.0;
                if !valid {
                    warnings.push(format!("GPU {}: invalid telemetry", gpu.device_id));
                    continue;
                }
                if gpu.temperature_celsius >= gpu_cfg.temperature_threshold {
                    warnings.push(format!(
                        "GPU {}: thermal limit ({:.1}°C)",
                        gpu.device_id, gpu.temperature_celsius
                    ));
                    continue;
                }
                if gpu.memory_usage >= gpu_cfg.memory_threshold {
                    warnings.push(format!(
                        "GPU {}: VRAM limit ({:.0}%)",
                        gpu.device_id,
                        gpu.memory_usage * 100.0
                    ));
                    continue;
                }
                if gpu.queue_depth >= gpu_cfg.max_queue_depth {
                    warnings.push(format!(
                        "GPU {}: queue full ({})",
                        gpu.device_id, gpu.queue_depth
                    ));
                    continue;
                }
                if gpu.utilization > gpu_cfg.utilization_threshold || gpu.power_usage_ratio > gpu_cfg.power_threshold {
                    if best_throttled.map_or(true, |b: &GpuMetrics| gpu.utilization < b.utilization) {
                        best_throttled = Some(gpu);
                    }
                    continue;
                }
                if best_ready.map_or(true, |b: &GpuMetrics| gpu.utilization < b.utilization) {
                    best_ready = Some(gpu);
                }
            }

            if let Some(gpu) = best_ready {
                reserved.insert(gpu.device_id);
                Some((
                    gpu.device_id,
                    GpuWorkloadAction::UseDevice {
                        device_id: gpu.device_id,
                    },
                ))
            } else if let Some(gpu) = best_throttled {
                reserved.insert(gpu.device_id);
                Some((
                    gpu.device_id,
                    GpuWorkloadAction::Throttle {
                        device_id: gpu.device_id,
                        delay: gpu_cfg.throttle_delay,
                    },
                ))
            } else {
                None
            }
        };

        match chosen {
            Some((device_id, action)) => (
                action,
                Some(GpuReservationGuard {
                    manager: self,
                    device_id,
                }),
            ),
            None => (
                GpuWorkloadAction::FallbackToCpu {
                    reason: "All GPUs saturated, overheated, or out of VRAM".to_string(),
                },
                None,
            ),
        }
    }
}
