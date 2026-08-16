use std::time::Duration;

#[derive(Debug, Clone)]
pub struct SystemMetrics {
    pub cpu_load: f32,
    pub memory_usage: f32,
    pub current_connections: usize,
    pub max_connections: usize,
}

#[derive(Debug, Clone)]
pub enum BackpressureAction {
    Normal,
    Warn { message: String },
    Throttle { delay: Duration },
    RejectNewConnections { reason: String, retry_after: Duration },
}

pub struct BackpressureManager {
    cpu_threshold: f32,
    memory_threshold: f32,
    connection_threshold: f32,
    cooldown: Duration,
}

impl BackpressureManager {
    pub fn new() -> Self {
        Self {
            cpu_threshold: 0.80,
            memory_threshold: 0.85,
            connection_threshold: 0.90,
            cooldown: Duration::from_secs(5),
        }
    }

    pub async fn check_and_apply(&self, metrics: &SystemMetrics) -> BackpressureAction {
        let cpu_load = metrics.cpu_load;
        let mem_usage = metrics.memory_usage;
        let conn_ratio = metrics.current_connections as f32 / metrics.max_connections as f32;
        
        if cpu_load > 0.95 || mem_usage > 0.95 || conn_ratio > 0.98 {
            return BackpressureAction::RejectNewConnections {
                reason: "System overloaded".to_string(),
                retry_after: Duration::from_secs(5),
            };
        } else if cpu_load > 0.80 || mem_usage > 0.80 || conn_ratio > 0.90 {
            return BackpressureAction::Throttle {
                delay: Duration::from_millis(100),
            };
        } else if cpu_load > 0.70 || mem_usage > 0.70 {
            return BackpressureAction::Warn {
                message: "System approaching limits".to_string(),
            };
        }
        
        BackpressureAction::Normal
    }
}