use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{RwLock, Semaphore};
use tokio::time::timeout;

use anyhow::{Result, anyhow};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::proxy::protocol::{
    ConnectionResult, ProtocolHandler, 
    ProtocolType, TrafficMeter, 
    proxy_tcp_with_metering,
};

pub const VLESS_VERSION: u8 = 0x01;
pub const VLESS_VERSION_TEST: u8 = 0x00;
pub const CMD_TCP_CONNECT: u8 = 0x01;
pub const CMD_UDP_CONNECT: u8 = 0x02;
pub const ATYP_IPV4: u8 = 0x01;
pub const ATYP_DOMAIN: u8 = 0x02;
pub const ATYP_IPV6: u8 = 0x03;
pub const MAX_PACKET_SIZE: usize = 8192;

#[derive(Debug, Clone)]
pub struct VlessRequest {
    pub version: u8,
    pub uuid: Uuid,
    pub command: u8,
    pub port: u16,
    pub address: Address,
    pub payload: Bytes,
    pub addons: Option<Bytes>
}

#[derive(Debug, Clone)]
pub struct VlessResponse {
    pub version: u8,
    pub addons: Option<Bytes>,
    pub payload: Bytes
}

impl VlessResponse {
    pub async fn error(message: &str) -> Self {
        Self {
            version: VLESS_VERSION,
            addons: None,
            payload: Bytes::from(message.to_string())
        }
    }

    pub async fn success(version: u8) -> Self {
        Self {
            version,
            addons: None,
            payload: Bytes::new()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Address {
    IPv4([u8; 4]),
    IPv6([u8; 16]),
    Domain(String)
}

impl Address {
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Address::IPv4(ip) => {
                let mut bytes: Vec<u8> = Vec::with_capacity(5);
                bytes.push(ATYP_IPV4);
                bytes.extend_from_slice(ip);
                bytes
            }
            Address::IPv6(ip) => {
                let mut bytes: Vec<u8> = Vec::with_capacity(17);
                bytes.push(ATYP_IPV6);
                bytes.extend_from_slice(ip);
                bytes
            }
            Address::Domain(domain) => {
                let mut bytes: Vec<u8> = Vec::with_capacity(1 + 1 + domain.len());
                bytes.push(ATYP_DOMAIN);
                bytes.push(domain.len() as u8);
                bytes.extend_from_slice(domain.as_bytes());
                bytes
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VlessUser {
    pub uuid: Uuid,
    pub name: String,
    pub flow: Option<String>,
    pub is_decoy: bool
}

#[derive(Clone)]
pub struct VlessUserPool {
    users: Arc<RwLock<Vec<VlessUser>>>,
    decoy_users: Arc<RwLock<Vec<VlessUser>>>
}

pub struct VlessHandler {
    users: Arc<VlessUserPool>,
    connection_semaphore: Arc<Semaphore>,
    max_connections: usize,
    timeout: Duration,
    decoy_ratio: f32,
    meter: Arc<TrafficMeter>
}

impl VlessHandler {
    pub async fn new(max_connections: usize, meter: Arc<TrafficMeter>) -> Self {
        Self {
            users: Arc::new(VlessUserPool::new().await),
            connection_semaphore: Arc::new(Semaphore::new(max_connections)),
            max_connections,
            timeout: Duration::from_secs(60),
            decoy_ratio: 0.83,
            meter
        }
    }

    pub async fn add_user(&self, user: VlessUser) {
        if user.is_decoy {
            self.users.add_decoy_user(user.uuid, &user.name, user.flow.clone()).await;
        } else {
            self.users.add_real_user(user.uuid, &user.name, user.flow.clone()).await;
        }
    }

    pub async fn handle_connection(
        &self,
        mut stream: TcpStream,
        client_addr: SocketAddr,
    ) -> Result<()> {
        let _permit: tokio::sync::SemaphorePermit<'_> = timeout(self.timeout, self.connection_semaphore.acquire()).await.map_err(|_| anyhow!("Connection limit reached"))?.map_err(|_| anyhow!("Semaphore error"))?;
        debug!(
            "New connection from {} (max_connections={}, timeout={:?}, decoy_ratio={})",
            client_addr, self.max_connections, self.timeout, self.decoy_ratio
        );
        let request: VlessRequest = self.read_request(&mut stream).await?;
        debug!(
            "Request from {}: {:?} payload_len={} addons={}",
            client_addr,
            request,
            request.payload.len(),
            request.addons.is_some()
        );
        let user: VlessUser = self.authenticate(&request).await?;
        debug!("User authenticated: {}", user.name);

        self.add_user(user.clone()).await;

        if user.is_decoy {
            self.handle_decoy_connection(&mut stream, &request).await?;
            return Ok(());
        }

        let user_id: String = user.uuid.to_string();
        if !self.meter.can_connect(&user_id, ProtocolType::Vless).await {
            warn!("User {} quota exceeded or unauthorized", user_id);
            self.write_response(&mut stream, &VlessResponse::error("quota exceeded").await).await?;
            return Ok(());
        }
        self.meter.connection_opened(&user_id, ProtocolType::Vless).await;

        let result: std::prelude::v1::Result<(), anyhow::Error> = match request.command {
            CMD_TCP_CONNECT => self.handle_tcp_connect(stream, request, user).await,
            CMD_UDP_CONNECT => self.handle_udp_connect(stream, request, user).await,
            _ => {
                self.meter.connection_closed(&user_id, ProtocolType::Vless).await;
                return Err(anyhow!("Unknown command: {}", request.command));
            }
        };

        self.meter.connection_closed(&user_id, ProtocolType::Vless).await;
        result
    }

    async fn read_request(&self, stream: &mut TcpStream) -> Result<VlessRequest> {
        let mut header: [u8; 24] = [0u8; 24];
        stream.read_exact(&mut header).await?;
        let version: u8 = header[0];
        if version != VLESS_VERSION && version != VLESS_VERSION_TEST {
            return Err(anyhow!("Unsupported VLESS version: {}", version));
        }
        let uuid_bytes: [u8; 16] = header[1..17].try_into().map_err(|_| anyhow!("Invalid UUID"))?;
        let uuid: Uuid = Uuid::from_bytes(uuid_bytes);
        let addon_len: usize = header[17] as usize;
        let mut addons: Option<Bytes> = None;
        if addon_len > 0 {
            let mut addon_buf: Vec<u8> = vec![0u8; addon_len];
            stream.read_exact(&mut addon_buf).await?;
            addons = Some(Bytes::from(addon_buf));
        }
        let mut cmd_buf: [u8; 1] = [0u8; 1];
        stream.read_exact(&mut cmd_buf).await?;
        let command: u8 = cmd_buf[0];
        let mut port_buf: [u8; 2] = [0u8; 2];
        stream.read_exact(&mut port_buf).await?;
        let port: u16 = u16::from_be_bytes(port_buf);
        let address: Address = self.read_address(stream).await?;
        let mut payload_buf: Vec<u8> = Vec::with_capacity(MAX_PACKET_SIZE);
        let _ = stream.read(&mut payload_buf).await;
        Ok(VlessRequest {
            version,
            uuid,
            command,
            port,
            address,
            payload: Bytes::from(payload_buf),
            addons,
        })
    }

    async fn read_address(&self, stream: &mut TcpStream) -> Result<Address> {
        let mut atyp_buf: [u8; 1] = [0u8; 1];
        stream.read_exact(&mut atyp_buf).await?;
        match atyp_buf[0] {
            ATYP_IPV4 => {
                let mut ip: [u8; 4] = [0u8; 4];
                stream.read_exact(&mut ip).await?;
                Ok(Address::IPv4(ip))
            }
            ATYP_IPV6 => {
                let mut ip: [u8; 16] = [0u8; 16];
                stream.read_exact(&mut ip).await?;
                Ok(Address::IPv6(ip))
            }
            ATYP_DOMAIN => {
                let mut len_buf: [u8; 1] = [0u8; 1];
                stream.read_exact(&mut len_buf).await?;
                let len: usize = len_buf[0] as usize;
                let mut domain: Vec<u8> = vec![0u8; len];
                stream.read_exact(&mut domain).await?;
                let domain_str: String = String::from_utf8(domain).map_err(|_| anyhow!("Invalid domain name"))?;
                Ok(Address::Domain(domain_str))
            }
            _ => Err(anyhow!("Unknown address type: {}", atyp_buf[0])),
        }
    }

    async fn authenticate(&self, request: &VlessRequest) -> Result<VlessUser> {
        let users: tokio::sync::RwLockReadGuard<'_, Vec<VlessUser>> = self.users.users.read().await;
        for user in users.iter() {
            if user.uuid == request.uuid {
                return Ok(user.clone());
            }
        }
        drop(users);

        let decoys: tokio::sync::RwLockReadGuard<'_, Vec<VlessUser>> = self.users.decoy_users.read().await;
        for user in decoys.iter() {
            if user.uuid == request.uuid {
                return Ok(user.clone());
            }
        }
        drop(decoys);

        Err(anyhow!("Authentication failed: UUID not found"))
    }

    async fn handle_decoy_connection(
        &self,
        stream: &mut TcpStream,
        request: &VlessRequest,
    ) -> Result<()> {
        debug!("Handling decoy connection from {}", request.uuid);

        let response: VlessResponse = VlessResponse {
            version: request.version,
            addons: None,
            payload: Bytes::from("OK"),
        };
        self.write_response(stream, &response).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        Ok(())
    }

    async fn handle_tcp_connect(
        &self,
        mut stream: TcpStream,
        request: VlessRequest,
        user: VlessUser,
    ) -> Result<()> {
        let target_addr: SocketAddr = self.resolve_address(&request.address, request.port).await?;
        let mut target: TcpStream = TcpStream::connect(target_addr).await.map_err(|e: std::io::Error| anyhow!("Failed to connect to target: {}", e))?;

        let addr_bytes = Address::Domain(target_addr.to_string()).to_bytes();
        let response: VlessResponse = VlessResponse {
            version: request.version,
            addons: None,
            payload: Bytes::from(addr_bytes),
        };
        self.write_response(&mut stream, &response).await?;

        if !request.payload.is_empty() {
            let _ = target.write_all(&request.payload).await;
        }

        let user_id: String = user.uuid.to_string();
        let result: std::prelude::v1::Result<(u64, u64), anyhow::Error> = proxy_tcp_with_metering(
            stream,
            target,
            Arc::clone(&self.meter),
            user_id.clone(),
            ProtocolType::Vless,
        ).await;
        self.meter.connection_closed(&user_id, ProtocolType::Vless).await;
        result.map(|_| ())
    }

    async fn handle_udp_connect(
        &self,
        mut stream: TcpStream,
        request: VlessRequest,
        user: VlessUser,
    ) -> Result<()> {
        let user_id: String = user.uuid.to_string();
        let target_addr: SocketAddr = self.resolve_address(&request.address, request.port).await?;
        let udp_socket: UdpSocket = UdpSocket::bind("0.0.0.0:0").await.map_err(|e: std::io::Error| anyhow!("Failed to bind UDP socket: {}", e))?;
        udp_socket.connect(target_addr).await.map_err(|e: std::io::Error| anyhow!("Failed to connect UDP socket: {}", e))?;
        let response: VlessResponse = VlessResponse::success(request.version).await;
        self.write_response(&mut stream, &response).await?;
        let (mut reader, mut writer) = stream.into_split();
        let udp_socket: Arc<UdpSocket> = Arc::new(udp_socket);
        let udp_socket_clone: Arc<UdpSocket> = Arc::clone(&udp_socket);
        let meter_clone: Arc<TrafficMeter> = Arc::clone(&self.meter);
        let user_id_clone: String = user_id.clone();
        let mut buf: [u8; MAX_PACKET_SIZE] = [0u8; MAX_PACKET_SIZE];
        let client_to_udp: tokio::task::JoinHandle<()> = tokio::spawn(async move {
            loop {
                match reader.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = udp_socket_clone.send(&buf[..n]).await {
                            tracing::warn!("Failed to send UDP packet to target: {}", e);
                            break;
                        }
                        meter_clone.record_traffic(&user_id_clone, ProtocolType::Vless, 0, n as u64).await;
                    }
                    Err(e) => {
                        tracing::warn!("Error reading from UDP client: {}", e);
                        break;
                    }
                }
            }
        });

        let udp_socket_clone: Arc<UdpSocket> = Arc::clone(&udp_socket);
        let meter_clone: Arc<TrafficMeter> = Arc::clone(&self.meter);
        let user_id_clone: String = user_id.clone();
        let mut buf2: [u8; MAX_PACKET_SIZE] = [0u8; MAX_PACKET_SIZE];
        let udp_to_client: tokio::task::JoinHandle<()> = tokio::spawn(async move {
            loop {
                match udp_socket_clone.recv(&mut buf2).await {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = writer.write_all(&buf2[..n]).await {
                            tracing::warn!("Failed to send UDP packet to client: {}", e);
                            break;
                        }
                        meter_clone.record_traffic(&user_id_clone, ProtocolType::Vless, n as u64, 0).await;
                    }
                    Err(e) => {
                        tracing::warn!("Error receiving from UDP target: {}", e);
                        break;
                    }
                }
            }
        });

        tokio::select! {
            _ = client_to_udp => {},
            _ = udp_to_client => {},
        }

        Ok(())
    }

    async fn write_response(&self, stream: &mut TcpStream, response: &VlessResponse) -> Result<()> {
        stream.write_all(&[response.version]).await?;
        let addon_len: u8 = response.addons.as_ref().map(|b: &Bytes| b.len()).unwrap_or(0) as u8;
        stream.write_all(&[addon_len]).await?;
        if let Some(addons) = &response.addons {
            stream.write_all(addons).await?;
        }
        stream.write_all(&response.payload).await?;
        stream.flush().await?;
        Ok(())
    }

    async fn resolve_address(&self, address: &Address, port: u16) -> Result<SocketAddr> {
        match address {
            Address::IPv4(ip) => {
                let ip: std::net::Ipv4Addr = std::net::Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]);
                Ok(SocketAddr::from((ip, port)))
            }
            Address::IPv6(ip) => {
                let ip: std::net::Ipv6Addr = std::net::Ipv6Addr::from(*ip);
                Ok(SocketAddr::from((ip, port)))
            }
            Address::Domain(domain) => {
                let addrs = tokio::net::lookup_host((domain.as_str(), port)).await?;
                addrs.into_iter().next().ok_or_else(|| anyhow!("Failed to resolve domain: {}", domain))
            }
        }
    }
}

impl VlessUserPool {
    pub async fn new() -> Self {
        Self {
            users: Arc::new(RwLock::new(Vec::new())),
            decoy_users: Arc::new(RwLock::new(Vec::new()))
        }
    }

    pub async fn add_real_user(&self, uuid: Uuid, name: &str, flow: Option<String>) {
        let user: VlessUser = VlessUser {
            uuid,
            name: name.to_string(),
            flow,
            is_decoy: false
        };
        self.users.write().await.push(user);
    }

    pub async fn add_decoy_user(&self, uuid: Uuid, name: &str, flow: Option<String>) {
        let user: VlessUser = VlessUser {
            uuid,
            name: name.to_string(),
            flow,
            is_decoy: true
        };
        self.decoy_users.write().await.push(user);
    }
}

#[async_trait::async_trait]
impl ProtocolHandler for VlessHandler {
    async fn protocol_type(&self) -> ProtocolType {
        ProtocolType::Vless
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
        Err(anyhow!(
            "VLESS UDP handled via TCP tunnel, not raw datagrams"
        ))
    }

    async fn supports_udp(&self) -> bool {
        true
    }

    async fn supports_decoy(&self) -> bool {
        true
    }
}
