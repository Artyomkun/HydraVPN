use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use bytes::Bytes;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tracing::{warn, debug};

use crate::proxy::protocol::{
    ConnectionResult, ProtocolHandler, ProtocolType, TrafficMeter,
    proxy_tcp_with_metering,
};

#[derive(Debug, Clone)]
pub struct Hysteria2User {
    pub id: String,
    pub password: Bytes,
    pub is_decoy: bool,
}

pub struct Hysteria2Handler {
    users: Arc<Vec<Hysteria2User>>,
    decoy_users: Arc<Vec<Hysteria2User>>,
    meter: Arc<TrafficMeter>,
}

impl Hysteria2Handler {
    pub fn new(meter: Arc<TrafficMeter>) -> Self {
        Self {
            users: Arc::new(Vec::new()),
            decoy_users: Arc::new(Vec::new()),
            meter,
        }
    }

    pub async fn add_user(&self, user: Hysteria2User) {
        let users: Arc<Vec<Hysteria2User>> = Arc::clone(&self.users);
        let decoys: Arc<Vec<Hysteria2User>> = Arc::clone(&self.decoy_users);
        if user.is_decoy {
            Arc::make_mut(&mut decoys.clone()).push(user);
        } else {
            Arc::make_mut(&mut users.clone()).push(user);
        }
    }

    fn authenticate(&self, user_id: &str, password: &Bytes) -> Option<Hysteria2User> {
        for user in self.users.iter().chain(self.decoy_users.iter()) {
            if user.id == user_id && user.password == *password {
                return Some(user.clone());
            }
        }
        None
    }

    async fn read_address(&self, stream: &mut TcpStream) -> Result<(String, u16)> {
        let mut atyp_buf: [u8; 1] = [0u8; 1];
        stream.read_exact(&mut atyp_buf).await?;

        let (host, port) = match atyp_buf[0] {
            0x01 => {
                let mut ip: [u8; 4] = [0u8; 4];
                stream.read_exact(&mut ip).await?;
                let host: String = format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]);
                let mut port_buf: [u8; 2] = [0u8; 2];
                stream.read_exact(&mut port_buf).await?;
                let port: u16 = u16::from_be_bytes(port_buf);
                (host, port)
            }
            0x03 => {
                let mut len_buf: [u8; 1] = [0u8; 1];
                stream.read_exact(&mut len_buf).await?;
                let len: usize = len_buf[0] as usize;
                let mut domain: Vec<u8> = vec![0u8; len];
                stream.read_exact(&mut domain).await?;
                let host: String = String::from_utf8(domain)
                    .map_err(|_| anyhow!("Invalid domain name"))?;
                let mut port_buf: [u8; 2] = [0u8; 2];
                stream.read_exact(&mut port_buf).await?;
                let port: u16 = u16::from_be_bytes(port_buf);
                (host, port)
            }
            0x04 => {
                let mut ip: [u8; 16] = [0u8; 16];
                stream.read_exact(&mut ip).await?;
                let host: String = format!(
                    "{:x}:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}",
                    u16::from_be_bytes([ip[0], ip[1]]),
                    u16::from_be_bytes([ip[2], ip[3]]),
                    u16::from_be_bytes([ip[4], ip[5]]),
                    u16::from_be_bytes([ip[6], ip[7]]),
                    u16::from_be_bytes([ip[8], ip[9]]),
                    u16::from_be_bytes([ip[10], ip[11]]),
                    u16::from_be_bytes([ip[12], ip[13]]),
                    u16::from_be_bytes([ip[14], ip[15]]),
                );
                let mut port_buf: [u8; 2] = [0u8; 2];
                stream.read_exact(&mut port_buf).await?;
                let port: u16 = u16::from_be_bytes(port_buf);
                (host, port)
            }
            _ => return Err(anyhow!("Unknown address type: {}", atyp_buf[0])),
        };

        Ok((host, port))
    }

    pub async fn handle_connection(
        &self,
        mut stream: TcpStream,
        client_addr: SocketAddr,
    ) -> Result<()> {
        debug!("New Hysteria2 connection from {}", client_addr);

        let mut user_id_len_buf: [u8; 1] = [0u8; 1];
        stream.read_exact(&mut user_id_len_buf).await?;
        let user_id_len: usize = user_id_len_buf[0] as usize;
        let mut user_id_buf: Vec<u8> = vec![0u8; user_id_len];
        stream.read_exact(&mut user_id_buf).await?;
        let user_id: String = String::from_utf8(user_id_buf)
            .map_err(|_| anyhow!("Invalid user id"))?;

        let mut password_len_buf: [u8; 1] = [0u8; 1];
        stream.read_exact(&mut password_len_buf).await?;
        let password_len: usize = password_len_buf[0] as usize;
        let mut password_buf: Vec<u8> = vec![0u8; password_len];
        stream.read_exact(&mut password_buf).await?;
        let password: Bytes = Bytes::from(password_buf);

        let user: Hysteria2User = match self.authenticate(&user_id, &password) {
            Some(u) => u,
            None => {
                warn!("Hysteria2 auth failed for {}", user_id);
                return Ok(());
            }
        };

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

        self.meter.connection_closed(&user.id, ProtocolType::Hysteria2).await;

        Ok(())
    }
}

#[async_trait::async_trait]
impl ProtocolHandler for Hysteria2Handler {
    fn protocol_type(&self) -> ProtocolType {
        ProtocolType::Hysteria2
    }

    async fn handle_tcp(
        &self,
        stream: TcpStream,
        client_addr: SocketAddr,
        _meter: Arc<TrafficMeter>,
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
        _meter: Arc<TrafficMeter>,
    ) -> Result<Bytes> {
        Err(anyhow!("Hysteria2 UDP not implemented in this handler"))
    }

    fn supports_udp(&self) -> bool {
        false
    }

    fn supports_decoy(&self) -> bool {
        true
    }
}