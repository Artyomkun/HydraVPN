use anyhow::Result;
use tokio::sync::Mutex;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub struct RateLimiter {
    limits: Mutex<HashMap<String, (u32, Instant)>>,
    max_requests_per_minute: u32,
}

impl RateLimiter {
    pub fn new(max_requests_per_minute: u32) -> Self {
        Self {
            limits: Mutex::new(HashMap::new()),
            max_requests_per_minute,
        }
    }
    
    pub async fn check_limit(&self, ip: &str) -> Result<()> {
        let mut limits: tokio::sync::MutexGuard<'_, HashMap<String, (u32, Instant)>> = self.limits.lock().await;
        let now: Instant = Instant::now();
        
        let entry: &mut (u32, Instant) = limits.entry(ip.to_string()).or_insert((0, now));
        
        if entry.1.elapsed() > Duration::from_secs(60) {
            *entry = (1, now);
            return Ok(());
        }
        
        if entry.0 >= self.max_requests_per_minute {
            anyhow::bail!("Rate limit exceeded for IP: {}", ip);
        }
        
        entry.0 += 1;
        Ok(())
    }
}