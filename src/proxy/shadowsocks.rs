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
    ProtocolType, TrafficMeter
};

pub const SS_VERSION: u8 = 0x01;
pub const ATYP_IPV4: u8 = 0x01;
pub const ATYP_DOMAIN: u8 = 0x03;
pub const ATYP_IPV6: u8 = 0x04;
pub const SUPPORTED_CIPHERS: [CipherMethod; 2] = [CipherMethod::Aes256Gcm, CipherMethod::ChaCha20Poly1305];

#[derive(Debug, Clone)]
pub struct ShadowsocksUser {
    pub id: String,
    pub password: Bytes,
    pub method: CipherMethod,
    pub is_decoy: bool
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherMethod {
    Aes256Gcm,
    ChaCha20Poly1305
}

impl CipherMethod {
    pub async fn key_len(&self) -> usize {
        match self {
            CipherMethod::Aes256Gcm => 32,
            CipherMethod::ChaCha20Poly1305 => 32,
        }
    }

    pub async fn nonce_len(&self) -> usize {
        match self {
            CipherMethod::Aes256Gcm => 12,
            CipherMethod::ChaCha20Poly1305 => 12,
        }
    }
}

pub struct ShadowsocksHandler {
    users: Arc<Mutex<Vec<ShadowsocksUser>>>,
    decoy_users: Arc<Mutex<Vec<ShadowsocksUser>>>,
    meter: Arc<TrafficMeter>
}

impl ShadowsocksHandler {
    pub async fn new(meter: Arc<TrafficMeter>) -> Self {
        Self {
            users: Arc::new(Mutex::new(Vec::new())),
            decoy_users: Arc::new(Mutex::new(Vec::new())),
            meter
        }
    }

    pub async fn add_user(&self, user: ShadowsocksUser) {
        if user.is_decoy {
            self.decoy_users.lock().await.push(user);
        } else {
            self.users.lock().await.push(user);
        }
    }

    async fn authenticate(&self, user_id: &str, password: &Bytes) -> Option<ShadowsocksUser> {
        let users: tokio::sync::MutexGuard<'_, Vec<ShadowsocksUser>> = self.users.lock().await;
        let decoys: tokio::sync::MutexGuard<'_, Vec<ShadowsocksUser>> = self.decoy_users.lock().await;
        for user in users.iter().chain(decoys.iter()) {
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
            ATYP_IPV4 => {
                let mut ip: [u8; 4] = [0u8; 4];
                stream.read_exact(&mut ip).await?;
                let host: String = format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]);
                let mut port_buf: [u8; 2] = [0u8; 2];
                stream.read_exact(&mut port_buf).await?;
                let port: u16 = u16::from_be_bytes(port_buf);
                (host, port)
            }
            ATYP_DOMAIN => {
                let mut len_buf: [u8; 1] = [0u8; 1];
                stream.read_exact(&mut len_buf).await?;
                let len: usize = len_buf[0] as usize;
                let mut domain: Vec<u8> = vec![0u8; len];
                stream.read_exact(&mut domain).await?;
                let host: String = String::from_utf8(domain).map_err(|_| anyhow!("Invalid domain name"))?;
                let mut port_buf: [u8; 2] = [0u8; 2];
                stream.read_exact(&mut port_buf).await?;
                let port: u16 = u16::from_be_bytes(port_buf);
                (host, port)
            }
            ATYP_IPV6 => {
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
        client_addr: SocketAddr
    ) -> Result<()> {
        debug!(
            "New Shadowsocks connection from {} (version={})",
            client_addr, SS_VERSION
        );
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

        let user: ShadowsocksUser = match self.authenticate(&user_id, &password).await {
            Some(u) => u,
            None => {
                warn!("Shadowsocks auth failed for {}", user_id);
                return Ok(());
            }
        };
        self.add_user(user.clone()).await;
        debug!(
            "Shadowsocks user {} authenticated (method={:?}, key_len={}, nonce_len={}, supported_ciphers={:?})",
            user.id,
            user.method,
            user.method.key_len(),
            user.method.nonce_len(),
            SUPPORTED_CIPHERS
        );

        if user.is_decoy {
            debug!("Decoy Shadowsocks connection from {}", user_id);
            let mut buf: [u8; 1024] = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            return Ok(());
        }

        if !self.meter.can_connect(&user.id, ProtocolType::Shadowsocks).await {
            warn!("User {} quota exceeded or unauthorized", user.id);
            return Ok(());
        }

        self.meter.connection_opened(&user.id, ProtocolType::Shadowsocks).await;

        let (target_host, target_port) = self.read_address(&mut stream).await?;
        let target_addr: SocketAddr = tokio::net::lookup_host((target_host.as_str(), target_port)).await?.next().ok_or_else(|| anyhow!("Failed to resolve target address: {}", target_host))?;
        let target: TcpStream = TcpStream::connect(target_addr).await?;
        let user_id_owned: String = user.id.clone();
        Self::proxy_tcp(
            stream,
            target,
            Arc::clone(&self.meter),
            user_id_owned,
            ProtocolType::Shadowsocks,
        ).await?;

        Ok(())
    }

    async fn proxy_tcp(
        mut client: TcpStream,
        mut target: TcpStream,
        meter: Arc<TrafficMeter>,
        user_id: String,
        protocol: ProtocolType
    ) -> Result<()> {
        let (mut client_reader, mut client_writer) = client.split();
        let (mut target_reader, mut target_writer) = target.split();

        let meter_c2t: Arc<TrafficMeter> = Arc::clone(&meter);
        let meter_t2c: Arc<TrafficMeter> = Arc::clone(&meter);
        let user_id_c2t: String = user_id.clone();
        let user_id_t2c: String = user_id;

        let client_to_target: impl Future<Output = std::prelude::v1::Result<(), anyhow::Error>> = async {
            let mut buf: [u8; 8192] = [0u8; 8192];
            loop {
                match client_reader.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = target_writer.write_all(&buf[..n]).await {
                            return Err(anyhow!("Failed to write to target: {}", e));
                        }
                        meter_c2t.record_traffic(&user_id_c2t, protocol, 0, n as u64).await;
                    }
                    Err(e) => return Err(anyhow!("Failed to read from client: {}", e)),
                }
            }
            Ok(())
        };

        let target_to_client: impl Future<Output = std::prelude::v1::Result<(), anyhow::Error>> = async {
            let mut buf: [u8; 8192] = [0u8; 8192];
            loop {
                match target_reader.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = client_writer.write_all(&buf[..n]).await {
                            return Err(anyhow!("Failed to write to client: {}", e));
                        }
                        meter_t2c.record_traffic(&user_id_t2c, protocol, n as u64, 0).await;
                    }
                    Err(e) => return Err(anyhow!("Failed to read from target: {}", e)),
                }
            }
            Ok(())
        };

        tokio::select! {
            result = client_to_target => result?,
            result = target_to_client => result?,
        }

        Ok(())
    }
}

impl ProtocolHandler for ShadowsocksHandler {
    async fn protocol_type(&self) -> ProtocolType {
        ProtocolType::Shadowsocks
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
        data: Bytes,
        client_addr: SocketAddr,
        meter: Arc<TrafficMeter>
    ) -> Result<Bytes> {
        Err(anyhow!("Shadowsocks UDP not implemented in this handler"))
    }

    async fn supports_udp(&self) -> bool {
        false
    }

    async fn supports_decoy(&self) -> bool {
        true
    }
}