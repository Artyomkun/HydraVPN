use dashmap::DashMap;
use dashmap::mapref::entry::Entry;
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

const WINDOW_DURATION: Duration = Duration::from_secs(60);
const CLEANUP_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RateLimitError {
    #[error("max_requests_per_minute must be greater than 0")]
    InvalidLimit,

    #[error("Rate limit exceeded for IP {ip}, retry after {retry_after:?}")]
    Exceeded { ip: String, retry_after: Duration },
}

#[derive(Debug, Clone, Copy)]
struct RateEntry {
    count: u32,
    window_start: Instant,
}

pub struct RateLimiter {
    limits: DashMap<String, RateEntry>,
    max_requests_per_minute: u32,
}

impl RateLimiter {
    pub async fn new(max_requests_per_minute: u32) -> Result<Self, RateLimitError> {
        if max_requests_per_minute == 0 {
            return Err(RateLimitError::InvalidLimit);
        }

        Ok(Self {
            limits: DashMap::new(),
            max_requests_per_minute,
        })
    }

    pub async fn max_requests_per_minute(&self) -> u32 {
        self.max_requests_per_minute
    }

    pub async fn check_limit(&self, ip: &str) -> Result<(), RateLimitError> {
        let now: Instant = Instant::now();
        if let Some(mut entry) = self.limits.get_mut(ip) {
            return self.evaluate_entry(&mut entry, now, ip).await;
        }
        match self.limits.entry(ip.to_string()) {
            Entry::Occupied(mut entry) => self.evaluate_entry(entry.get_mut(), now, ip).await,
            Entry::Vacant(entry) => {
                entry.insert(RateEntry {
                    count: 1,
                    window_start: now,
                });
                Ok(())
            }
        }
    }

    async fn evaluate_entry(
        &self,
        entry: &mut RateEntry,
        now: Instant,
        ip: &str,
    ) -> Result<(), RateLimitError> {
        let elapsed = now.duration_since(entry.window_start);
        if elapsed >= WINDOW_DURATION {
            entry.count = 1;
            entry.window_start = now;
            return Ok(());
        }

        if entry.count >= self.max_requests_per_minute {
            return Err(RateLimitError::Exceeded {
                ip: ip.to_string(),
                retry_after: WINDOW_DURATION.saturating_sub(elapsed),
            });
        }

        entry.count += 1;
        Ok(())
    }

    pub async fn spawn_cleanup_task(
        self: Arc<Self>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval: tokio::time::Interval = tokio::time::interval(CLEANUP_INTERVAL);
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        let now = Instant::now();
                        self.limits.retain(|_, entry| now.duration_since(entry.window_start) < WINDOW_DURATION);
                    }
                    res = shutdown_rx.changed() => {
                        if res.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        })
    }
}