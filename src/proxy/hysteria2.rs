use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use bytes::Bytes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::proxy::protocol::{
    ConnectionResult, ProtocolHandler, 
    ProtocolType, TrafficMeter, proxy_tcp_with_metering, read_address
};

#[derive(Debug, Clone)]
pub struct Hysteria2User {
    pub id: String,
    pub password: Bytes,
    pub is_decoy: bool
}

pub struct Hysteria2Handler {
    users: Arc<Mutex<Vec<Hysteria2User>>>,
    decoy_users: Arc<Mutex<Vec<Hysteria2User>>>,
    meter: Arc<TrafficMeter>
}

impl Hysteria2Handler {
    pub async fn new(meter: Arc<TrafficMeter>) -> Self {
        Self {
            users: Arc::new(Mutex::new(Vec::new())),
            decoy_users: Arc::new(Mutex::new(Vec::new())),
            meter,
        }
    }

    pub async fn add_user(&self, user: Hysteria2User) {
        if user.is_decoy {
            self.decoy_users.lock().await.push(user);
        } else {
            self.users.lock().await.push(user);
        }
    }

    async fn authenticate(&self, user_id: &str, password: &Bytes) -> Option<Hysteria2User> {
        let users: tokio::sync::MutexGuard<'_, Vec<Hysteria2User>> = self.users.lock().await;
        let decoys: tokio::sync::MutexGuard<'_, Vec<Hysteria2User>> = self.decoy_users.lock().await;
        for user in users.iter().chain(decoys.iter()) {
            if user.id == user_id && user.password == *password {
                return Some(user.clone());
            }
        }
        None
    }

    pub async fn handle_connection(
        &self,
        mut stream: TcpStream,
        client_addr: SocketAddr
    ) -> Result<()> {
        debug!("New Hysteria2 connection from {}", client_addr);

        let mut user_id_len_buf: [u8; 1] = [0u8; 1];
        stream.read_exact(&mut user_id_len_buf).await?;
        let user_id_len: usize = user_id_len_buf[0] as usize;
        let mut user_id_buf: Vec<u8> = vec![0u8; user_id_len];
        stream.read_exact(&mut user_id_buf).await?;
        let user_id: String = String::from_utf8(user_id_buf).map_err(|_| anyhow!("Invalid user id"))?;
        let mut password_len_buf: [u8; 1] = [0u8; 1];
        stream.read_exact(&mut password_len_buf).await?;
        let password_len: usize = password_len_buf[0] as usize;
        let mut password_buf: Vec<u8> = vec![0u8; password_len];
        stream.read_exact(&mut password_buf).await?;
        let password: Bytes = Bytes::from(password_buf);

        let user: Hysteria2User = match self.authenticate(&user_id, &password).await {
            Some(u) => u,
            None => {
                warn!("Hysteria2 auth failed for {}", user_id);
                return Ok(());
            }
        };

        self.add_user(user.clone()).await;
        debug!("Hysteria2 user {} authenticated", user_id);

        if user.is_decoy {
            debug!("Decoy Hysteria2 connection from {}", user_id);
            let mut buf: [u8; 1024] = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            return Ok(());
        }

        if !self.meter.can_connect(&user.id, ProtocolType::Hysteria2).await {
            warn!("User {} quota exceeded or unauthorized", user.id);
            return Ok(());
        }
        self.meter.connection_opened(&user.id, ProtocolType::Hysteria2).await;
        let (target_host, target_port) = read_address(&mut stream).await?;
        let target_addr: SocketAddr = tokio::net::lookup_host((target_host.as_str(), target_port)).await?.next().ok_or_else(|| anyhow!("Failed to resolve target address: {}", target_host))?;
        let target: TcpStream = TcpStream::connect(target_addr).await?;
        let user_id_owned: String = user.id.clone();
        proxy_tcp_with_metering(
            stream,
            target,
            Arc::clone(&self.meter),
            user_id_owned,
            ProtocolType::Hysteria2,
        ).await?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl ProtocolHandler for Hysteria2Handler {
    async fn protocol_type(&self) -> ProtocolType {
        ProtocolType::Hysteria2
    }

    async fn handle_tcp(
        &self,
        stream: TcpStream,
        client_addr: SocketAddr,
        _meter: Arc<TrafficMeter>
    ) -> Result<ConnectionResult> {
        let start: std::time::Instant = std::time::Instant::now();
        self.handle_connection(stream, client_addr).await?;
        Ok(ConnectionResult {
            bytes_in: 0,
            bytes_out: 0,
            duration: start.elapsed(),
        })
    }

    async fn handle_udp(
        &self,
        _data: Bytes,
        _client_addr: SocketAddr,
        _meter: Arc<TrafficMeter>
    ) -> Result<Bytes> {
        Err(anyhow!("Hysteria2 UDP not implemented in this handler"))
    }

    async fn supports_udp(&self) -> bool {
        false
    }

    async fn supports_decoy(&self) -> bool {
        true
    }
}
