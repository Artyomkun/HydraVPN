use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

const DEFAULT_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PoolError {
    #[error("Timeout waiting for connection ({0:?})")]
    Timeout(Duration),

    #[error("Maximum connections must be greater than zero")]
    InvalidMaxConnections,

    #[error("Acquire timeout must be greater than zero")]
    InvalidTimeout,

    #[error("Connection pool is closed")]
    Closed,
}

pub struct PooledConnection {
    pub id: Uuid,
    pub node: String,
    pub permit: OwnedSemaphorePermit,
    pub active_connections: Arc<AtomicUsize>,
}

impl PooledConnection {
    async fn new(
        node: String,
        permit: OwnedSemaphorePermit,
        active_connections: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            node,
            permit: permit,
            active_connections,
        }
    }

    pub async fn release(self) {
        drop(self);
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        let previous: usize = self.active_connections.fetch_sub(1, Ordering::AcqRel);
        tracing::debug!(
            "🔓 Connection {} (node={}) released, active: {}",
            self.id,
            self.node,
            previous.saturating_sub(1)
        );
    }
}

#[derive(Clone)]
pub struct ConnectionPool {
    max_connections: usize,
    acquire_timeout: Duration,
    semaphore: Arc<Semaphore>,
    active_connections: Arc<AtomicUsize>,
}

impl ConnectionPool {
    pub async fn new(max_connections: usize) -> Result<Self, PoolError> {
        Self::with_timeout(max_connections, DEFAULT_ACQUIRE_TIMEOUT).await
    }

    pub async fn with_timeout(
        max_connections: usize,
        acquire_timeout: Duration,
    ) -> Result<Self, PoolError> {
        if max_connections == 0 {
            return Err(PoolError::InvalidMaxConnections);
        }
        if acquire_timeout == Duration::ZERO {
            return Err(PoolError::InvalidTimeout);
        }

        Ok(Self {
            max_connections,
            acquire_timeout,
            semaphore: Arc::new(Semaphore::new(max_connections)),
            active_connections: Arc::new(AtomicUsize::new(0)),
        })
    }

    pub async fn acquire(&self) -> Result<PooledConnection, PoolError> {
        self.acquire_for_node("default").await
    }

    pub async fn acquire_for_node(
        &self,
        node: impl Into<String>,
    ) -> Result<PooledConnection, PoolError> {
        if self.semaphore.is_closed() {
            return Err(PoolError::Closed);
        }

        let permit: OwnedSemaphorePermit = tokio::time::timeout(
            self.acquire_timeout,
            Arc::clone(&self.semaphore).acquire_owned(),
        ).await.map_err(|_| {
            tracing::warn!("⏰ Timeout waiting for connection ({:?})", self.acquire_timeout);
            PoolError::Timeout(self.acquire_timeout)
        })?.map_err(|_| {
            tracing::error!("🔒 Failed to acquire permit: pool closed");
            PoolError::Closed
        })?;

        if self.semaphore.is_closed() {
            drop(permit);
            return Err(PoolError::Closed);
        }

        let new_count: usize = self.active_connections.fetch_add(1, Ordering::AcqRel) + 1;

        if new_count % 100 == 0 || new_count == 1 {
            tracing::info!(
                "📊 Active connections: {}/{} (available: {})",
                new_count,
                self.max_connections,
                self.semaphore.available_permits()
            );
        }

        Ok(PooledConnection::new(
            node.into(),
            permit,
            Arc::clone(&self.active_connections),
        ).await)
    }

    pub async fn close(&self) {
        self.semaphore.close();
        tracing::info!("🔒 Connection pool closed");
    }

    pub async fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    pub async fn available_connections(&self) -> usize {
        self.semaphore.available_permits()
    }

    pub async fn is_closed(&self) -> bool {
        self.semaphore.is_closed()
    }

    pub async fn max_connections(&self) -> usize {
        self.max_connections
    }
}