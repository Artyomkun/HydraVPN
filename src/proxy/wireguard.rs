use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use bytes::Bytes;
use chacha20poly1305::{
    ChaCha20Poly1305, Key, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::{debug, warn};

use crate::proxy::protocol::{
    ConnectionResult, ProtocolHandler, 
    ProtocolType, TrafficMeter
};

#[derive(Debug, Clone)]
pub struct WireGuardUser {
    pub id: String,
    pub public_key: Bytes,
    pub private_key: Bytes,
    pub allowed_ips: Vec<String>,
    pub endpoint: Option<String>,
    pub is_decoy: bool
}

pub struct WireGuardHandler {
    pub users: Arc<Vec<WireGuardUser>>,
    pub decoy_users: Arc<Vec<WireGuardUser>>,
    pub meter: Arc<TrafficMeter>
}

impl WireGuardHandler {
    pub async fn new(meter: Arc<TrafficMeter>) -> Self {
        Self {
            users: Arc::new(Vec::new()),
            decoy_users: Arc::new(Vec::new()),
            meter,
        }
    }

    pub async fn add_user(&mut self, user: WireGuardUser) {
        if user.is_decoy {
            Arc::make_mut(&mut self.decoy_users).push(user);
        } else {
            Arc::make_mut(&mut self.users).push(user);
        }
    }

    async fn authenticate(&self, public_key: &Bytes) -> Option<WireGuardUser> {
        for user in self.users.iter().chain(self.decoy_users.iter()) {
            if user.public_key == *public_key {
                return Some(user.clone());
            }
        }
        None
    }

    async fn decrypt_packet(&self, packet: &[u8], private_key: &[u8]) -> anyhow::Result<Vec<u8>> {
        if packet.len() < 12 + 16 {
            return Err(anyhow!("Packet too short"));
        }
        let key: &Key = private_key.try_into().map_err(|_| anyhow!("Invalid key length"))?;
        let nonce: &Nonce = packet[0..12].try_into().map_err(|_| anyhow!("Invalid nonce length"))?;
        let cipher = ChaCha20Poly1305::new(key);
        let ciphertext: &[u8] = &packet[12..];
        let plaintext: Vec<u8> = cipher.decrypt(nonce, Payload::from(ciphertext)).map_err(|e: aes_gcm::Error| anyhow!("Decryption failed: {}", e))?;
        Ok(plaintext)
    }

    pub async fn handle_connection(
        &self,
        mut stream: TcpStream,
        client_addr: SocketAddr,
    ) -> Result<()> {
        debug!("New WireGuard connection from {}", client_addr);
        let mut pubkey_buf: [u8; 32] = [0u8; 32];
        stream.read_exact(&mut pubkey_buf).await?;
        let public_key: Bytes = Bytes::from(pubkey_buf.to_vec());

        let user: WireGuardUser = match self.authenticate(&public_key).await {
            Some(u) => u,
            None => {
                warn!("WireGuard auth failed for key {:?}", public_key);
                return Ok(());
            }
        };

        if user.is_decoy {
            debug!("Decoy WireGuard connection from {}", user.id);
            let mut buf: [u8; 1024] = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            return Ok(());
        }

        if !self.meter.can_connect(&user.id, ProtocolType::WireGuard).await {
            warn!("User {} quota exceeded or unauthorized", user.id);
            return Ok(());
        }

        self.meter.connection_opened(&user.id, ProtocolType::WireGuard).await;

        let response: Bytes = Bytes::from(format!("OK allowed_ips={}", user.allowed_ips.join(",")));
        stream.write_all(&response).await?;

        if let Some(endpoint) = &user.endpoint {
            let mut remote: TcpStream = TcpStream::connect(endpoint.as_str()).await?;
            let (mut rx, mut tx) = stream.split();
            let (mut remote_rx, mut remote_tx) = remote.split();
            let client_to_remote: impl Future<Output = ()> = async {
                let _ = tokio::io::copy(&mut rx, &mut remote_tx).await;
            };
            let remote_to_client: impl Future<Output = ()> = async {
                let _ = tokio::io::copy(&mut remote_rx, &mut tx).await;
            };
            tokio::join!(client_to_remote, remote_to_client);
            self.meter.connection_closed(&user.id, ProtocolType::WireGuard).await;
            return Ok(());
        }

        let mut buf: [u8; 4096] = [0u8; 4096];
        loop {
            match stream.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(decrypted) = self.decrypt_packet(&buf[..n], &user.private_key).await {
                        self.meter.record_traffic(
                            &user.id,
                            ProtocolType::WireGuard,
                            decrypted.len() as u64,
                            0,
                        ).await;
                    } else {
                        self.meter.record_traffic(&user.id, ProtocolType::WireGuard, 0, n as u64).await;
                    }
                }
                Err(e) => {
                    warn!("WireGuard connection error: {}", e);
                    break;
                }
            }
        }

        self.meter.connection_closed(&user.id, ProtocolType::WireGuard).await;
        Ok(())
    }
}

impl ProtocolHandler for WireGuardHandler {
    async fn protocol_type(&self) -> ProtocolType {
        ProtocolType::WireGuard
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
        Err(anyhow!(
            "WireGuard UDP handled via TUN interface, not raw datagrams"
        ))
    }

    async fn supports_udp(&self) -> bool {
        true
    }

    async fn supports_decoy(&self) -> bool {
        true
    }
}