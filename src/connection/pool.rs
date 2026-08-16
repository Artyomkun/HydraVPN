use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, OwnedSemaphorePermit};
use uuid::Uuid;
use thiserror::Error;

#[derive(Debug, Clone, Error)]
pub enum PoolError {
    #[error("Timeout waiting for connection (5s)")]
    Timeout,
    
    #[error("Maximum connections reached: {0}/{1}")]
    MaxConnectionsReached(usize, usize),
    
    #[error("Connection pool is closed")]
    Closed,
}

pub struct PooledConnection {
    pub id: Uuid,
    pub node: String,
    pub permit: OwnedSemaphorePermit,
    active_connections: Arc<AtomicUsize>,
}

impl PooledConnection {
    pub fn new(node: String, permit: OwnedSemaphorePermit, active_connections: Arc<AtomicUsize>) -> Self {
        Self {
            id: Uuid::new_v4(),
            node,
            permit,
            active_connections,
        }
    }
    
    pub fn release(self) {
        tracing::debug!("🔓 Connection {} released", self.id);
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        self.active_connections.fetch_sub(1, Ordering::SeqCst);
        tracing::debug!("🔓 Connection {} dropped, active: {}", 
            self.id, 
            self.active_connections.load(Ordering::SeqCst)
        );
    }
}

pub struct ConnectionPool {
    max_connections: usize,
    semaphore: Arc<Semaphore>,
    active_connections: Arc<AtomicUsize>,
    is_closed: Arc<AtomicUsize>,
}

impl ConnectionPool {
    pub fn new(max_connections: usize) -> Self {
        Self {
            max_connections,
            semaphore: Arc::new(Semaphore::new(max_connections)),
            active_connections: Arc::new(AtomicUsize::new(0)),
            is_closed: Arc::new(AtomicUsize::new(0)),
        }
    }
    
    pub async fn acquire(&self) -> Result<PooledConnection, PoolError> {
        if self.is_closed.load(Ordering::SeqCst) == 1 {
            return Err(PoolError::Closed);
        }
        
        let current = self.active_connections.load(Ordering::SeqCst);
        if current >= self.max_connections {
            tracing::warn!("⚠️ Pool full: {}/{}", current, self.max_connections);
            return Err(PoolError::MaxConnectionsReached(current, self.max_connections));
        }
        
        let permit = tokio::time::timeout(
            Duration::from_secs(5),
            Arc::clone(&self.semaphore).acquire_owned()
        )
        .await
        .map_err(|_| {
            tracing::warn!("⏰ Timeout waiting for connection");
            PoolError::Timeout
        })?
        .map_err(|_| {
            tracing::error!("🔒 Failed to acquire permit");
            PoolError::Closed
        })?;
        
        let new_count: usize = self.active_connections.fetch_add(1, Ordering::SeqCst) + 1;
        
        if new_count % 100 == 0 || new_count == 1 {
            tracing::info!(
                "📊 Active connections: {}/{} (available: {})",
                new_count,
                self.max_connections,
                self.semaphore.available_permits()
            );
        }

        Ok(PooledConnection::new(
            "default".to_string(),
            permit,
            Arc::clone(&self.active_connections),
        ))
    }
    
    pub fn close(&self) {
        self.is_closed.store(1, Ordering::SeqCst);
        tracing::info!("🔒 Connection pool closed");
    }
    
    pub fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::SeqCst)
    }
    
    pub fn available_connections(&self) -> usize {
        self.semaphore.available_permits()
    }
    
    pub fn is_closed(&self) -> bool {
        self.is_closed.load(Ordering::SeqCst) == 1
    }
    
    pub fn max_connections(&self) -> usize {
        self.max_connections
    }
}