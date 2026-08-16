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
use tracing::{warn, debug};

use crate::proxy::protocol::{
    ConnectionResult, ProtocolHandler, ProtocolType, TrafficMeter,
};

#[derive(Debug, Clone)]
pub struct WireGuardUser {
    pub id: String,
    pub public_key: Bytes,
    pub private_key: Bytes,
    pub allowed_ips: Vec<String>,
    pub endpoint: Option<String>,
    pub is_decoy: bool,
}

pub struct WireGuardHandler {
    users: Arc<Vec<WireGuardUser>>,
    decoy_users: Arc<Vec<WireGuardUser>>,
    meter: Arc<TrafficMeter>,
}

impl WireGuardHandler {
    pub fn new(meter: Arc<TrafficMeter>) -> Self {
        Self {
            users: Arc::new(Vec::new()),
            decoy_users: Arc::new(Vec::new()),
            meter,
        }
    }

    pub async fn add_user(&self, user: WireGuardUser) {
        if user.is_decoy {
            Arc::make_mut(&mut self.decoy_users.clone()).push(user);
        } else {
            Arc::make_mut(&mut self.users.clone()).push(user);
        }
    }

    fn authenticate(&self, public_key: &Bytes) -> Option<WireGuardUser> {
        for user in self.users.iter().chain(self.decoy_users.iter()) {
            if user.public_key == *public_key {
                return Some(user.clone());
            }
        }
        None
    }

    fn decrypt_packet(&self, packet: &[u8], private_key: &Bytes) -> Result<Vec<u8>> {
        if packet.len() < 12 + 16 {
            return Err(anyhow!("Packet too short"));
        }

        let key: &Key = Key::from_slice(private_key);
        let cipher = ChaCha20Poly1305::new(key);

        let nonce: &Nonce = Nonce::from_slice(&packet[0..12]);
        let ciphertext: &[u8] = &packet[12..];

        let plaintext: Vec<u8> = cipher
            .decrypt(nonce, Payload::from(ciphertext))
            .map_err(|e: aes_gcm::Error| anyhow!("Decryption failed: {}", e))?;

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

        let user: WireGuardUser = match self.authenticate(&public_key) {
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

        let response: Bytes = Bytes::from(format!(
            "OK allowed_ips={}",
            user.allowed_ips.join(",")
        ));
        stream.write_all(&response).await?;

        let mut buf: [u8; 4096] = [0u8; 4096];
        loop {
            match stream.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(decrypted) = self.decrypt_packet(&buf[..n], &user.private_key) {
                        self.meter.record_traffic(&user.id, ProtocolType::WireGuard, decrypted.len() as u64, 0).await;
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

#[async_trait::async_trait]
impl ProtocolHandler for WireGuardHandler {
    fn protocol_type(&self) -> ProtocolType {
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
        Err(anyhow!("WireGuard UDP handled via TUN interface, not raw datagrams"))
    }

    fn supports_udp(&self) -> bool {
        true
    }

    fn supports_decoy(&self) -> bool {
        true
    }
}