use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::RwLock;
use tracing::info;
use uuid::Uuid;

use crate::node::pool::NodePool;
use crate::proxy::manager::ProxyManager;
use crate::db::models::Node;

#[derive(Debug, Clone, Serialize)]
pub struct MobileServer {
    pub id: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub country: String,
    pub city: String,
    pub uuid: String,
    #[serde(rename = "isActive")]
    pub is_active: bool,
    pub ping: u32,
    pub load: u32,
    pub protocols: Vec<String>
}

#[derive(Debug, Clone, Serialize)]
pub struct ServersResponse {
    pub servers: Vec<MobileServer>
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectRequest {
    pub server_id: String,
    pub protocol: String
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectResponse {
    pub status: String,
    pub connection_id: String,
    pub server_id: String,
    pub protocol: String,
    pub connected_at: OffsetDateTime
}

#[derive(Debug, Clone, Serialize)]
pub struct DisconnectResponse {
    pub status: String,
    pub disconnected_at: OffsetDateTime
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsResponse {
    pub username: String,
    pub email: String,
    pub active_connections: u32,
    pub total_bytes: u64,
    pub total_proxies: u32,
    pub active_proxies: u32,
    pub killed_total: u32,
    pub regenerated_total: u32,
    pub protocols: HashMap<String, u32>,
    pub connected_server: Option<MobileServer>,
    pub uptime: String
}

#[derive(Debug, Clone, Serialize)]
pub struct UserResponse {
    pub id: String,
    pub email: String,
    pub username: String,
    pub connections: u64,
    #[serde(rename = "bytesTransferred")]
    pub bytes_transferred: u64,
    #[serde(rename = "daysLeft")]
    pub days_left: u32,
    #[serde(rename = "activeProtocols")]
    pub active_protocols: Vec<String>
}

#[derive(Clone)]
pub struct MobileApiState {
    pub pool: Arc<NodePool>,
    pub proxy_manager: Arc<ProxyManager>,
    pub mobile: Arc<MobileState>,
    pub started_at: OffsetDateTime
}

pub async fn list_servers(State(state): State<MobileApiState>) -> Json<ServersResponse> {
    let nodes: Vec<crate::db::models::Node> = state.pool.get_all_nodes().await;
    let mut servers: Vec<MobileServer> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        servers.push(server_from_node(i, node).await);
    }

    Json(ServersResponse { servers })
}

pub async fn connect(
    State(state): State<MobileApiState>,
    Json(request): Json<ConnectRequest>
) -> Json<ConnectResponse> {
    let connection_id: String = state.mobile.connect(&request.server_id, &request.protocol).await;
    let connected_at: OffsetDateTime = OffsetDateTime::now_utc();
    let protocol: String = state.mobile.connection_protocol(&connection_id).await.unwrap_or_default();
    let conn_connected_at: OffsetDateTime = state.mobile.connection_connected_at(&connection_id).await.unwrap_or(connected_at);
    info!(
        "Mobile connect: id={} server={} protocol={} connected_at={:?}",
        connection_id, request.server_id, protocol, conn_connected_at
    );
    Json(ConnectResponse {
        status: "connected".to_string(),
        connection_id,
        server_id: request.server_id.clone(),
        protocol: request.protocol,
        connected_at,
    })
}

pub async fn disconnect(State(state): State<MobileApiState>) -> Json<DisconnectResponse> {
    if let Some(conn) = state.mobile.any().await {
        let conn_id: String = conn.id.to_string();
        let protocol: String = state.mobile.connection_protocol(&conn_id).await.unwrap_or_default();
        let conn_connected_at: OffsetDateTime = state.mobile.connection_connected_at(&conn_id).await.unwrap_or(OffsetDateTime::now_utc());
        info!(
            "Mobile disconnect: id={} server={} protocol={} connected_at={:?}",
            conn_id, conn.server_id, protocol, conn_connected_at
        );
        state.mobile.disconnect(&conn_id).await;
    }
    Json(DisconnectResponse {
        status: "disconnected".to_string(),
        disconnected_at: OffsetDateTime::now_utc(),
    })
}

pub async fn get_stats(State(state): State<MobileApiState>) -> Json<StatsResponse> {
    let proxy_stats: crate::proxy::manager::ProxyStats = state.proxy_manager.get_stats().await;

    let connected_server: Option<MobileServer> = match state.mobile.any().await {
        Some(conn) => Some(server_default_by_id(&conn.server_id).await),
        None => None,
    };

    let elapsed: time::Duration = OffsetDateTime::now_utc() - state.started_at;
    let uptime: String = format!(
        "{}h {}m",
        elapsed.whole_hours(),
        elapsed.whole_minutes() % 60
    );

    Json(StatsResponse {
        username: "hydra_user".to_string(),
        email: "user@hydravpn.net".to_string(),
        active_connections: proxy_stats.active_connections,
        total_bytes: proxy_stats.total_bytes,
        total_proxies: proxy_stats.total_proxies,
        active_proxies: proxy_stats.active_proxies,
        killed_total: proxy_stats.killed_total,
        regenerated_total: proxy_stats.regenerated_total,
        protocols: HashMap::new(),
        connected_server,
        uptime,
    })
}

pub async fn get_user() -> Json<UserResponse> {
    Json(UserResponse {
        id: "hydra-001".to_string(),
        email: "hydra@hydra.com".to_string(),
        username: "hydra user".to_string(),
        connections: 12,
        bytes_transferred: 1_048_576 * 250,
        days_left: 27,
        active_protocols: vec!["VLESS".to_string(), "WireGuard".to_string()],
    })
}

#[derive(Debug, Clone)]
pub struct MobileConnection {
    pub id: Uuid,
    pub server_id: String,
    pub protocol: String,
    pub connected_at: OffsetDateTime,
}

#[derive(Clone)]
pub struct MobileState {
    pub connections: Arc<RwLock<HashMap<String, MobileConnection>>>
}

impl MobileState {
    pub async fn new() -> Self {
        Self {
            connections: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn connection_protocol(&self, connection_id: &str) -> Option<String> {
        self.connections.read().await.get(connection_id).map(|conn: &MobileConnection| conn.protocol.clone())
    }

    pub async fn connection_connected_at(&self, connection_id: &str) -> Option<OffsetDateTime> {
        self.connections.read().await.get(connection_id).map(|conn: &MobileConnection| conn.connected_at)
    }

    pub async fn connect(&self, server_id: &str, protocol: &str) -> String {
        let id: Uuid = Uuid::new_v4();
        let conn: MobileConnection = MobileConnection {
            id,
            server_id: server_id.to_string(),
            protocol: protocol.to_string(),
            connected_at: OffsetDateTime::now_utc(),
        };
        self.connections.write().await.insert(id.to_string(), conn);
        id.to_string()
    }

    pub async fn disconnect(&self, connection_id: &str) -> bool {
        self.connections.write().await.remove(connection_id).is_some()
    }

    pub async fn any(&self) -> Option<MobileConnection> {
        self.connections.read().await.values().next().cloned()
    }
}

const LOCATIONS: &[(&str, &str, &str)] = &[
    ("US East", "USA", "New York"),
    ("EU West", "Germany", "Frankfurt"),
    ("Asia Pacific", "Japan", "Tokyo"),
    ("EU Central", "Netherlands", "Amsterdam"),
    ("US West", "USA", "Los Angeles"),
    ("South Asia", "Singapore", "Singapore"),
    ("Scandinavia", "Sweden", "Stockholm"),
    ("Middle East", "UAE", "Dubai"),
    ("Latin America", "Brazil", "São Paulo"),
    ("Oceania", "Australia", "Sydney"),
];

const PROTOCOLS: &[&str] = &["VLESS", "Shadowsocks", "Trojan", "WireGuard", "Hysteria2"];

async fn server_from_node(index: usize, node: &Node) -> MobileServer {
    let (name, country, city): (&str, &str, &str) = LOCATIONS[index % LOCATIONS.len()];
    let seed: u64 = node.id.as_u128() as u64;
    let uuid: String = Uuid::new_v4().to_string();
    MobileServer {
        id: node.id.to_string(),
        name: name.to_string(),
        address: node.address.clone(),
        port: node.port,
        country: country.to_string(),
        city: city.to_string(),
        uuid,
        is_active: node.status == "active",
        ping: (20 + (seed % 60)) as u32,
        load: (5 + (seed / 7) % 55) as u32,
        protocols: PROTOCOLS.iter().map(|p: &&str| p.to_string()).collect(),
    }
}

async fn server_default_by_id(server_id: &str) -> MobileServer {
    let mut index: usize = 0;
    for (i, (_, _, _)) in LOCATIONS.iter().enumerate() {
        if i as u64 == server_id.as_bytes().iter().fold(0u64, |acc: u64, b: &u8| acc.wrapping_add(*b as u64)) % 10 {
            index = i;
            break;
        }
    }
    let (name, country, city): (&str, &str, &str) = LOCATIONS[index % LOCATIONS.len()];
    let uuid: String = Uuid::new_v4().to_string();
    MobileServer {
        id: server_id.to_string(),
        name: name.to_string(),
        address: format!(
            "server-{}.hydravpn.net",
            name.to_lowercase().replace(' ', "-")
        ),
        port: 443,
        country: country.to_string(),
        city: city.to_string(),
        uuid,
        is_active: true,
        ping: 25 + (index as u32 * 13) % 60,
        load: (10 + index as u32 * 7) % 60,
        protocols: PROTOCOLS.iter().map(|p: &&str| p.to_string()).collect(),
    }
}

pub async fn mobile_routes(
    pool: Arc<NodePool>,
    proxy_manager: Arc<ProxyManager>,
    mobile_state: Arc<MobileState>,
) -> Router {
    let state: MobileApiState = MobileApiState {
        pool,
        proxy_manager,
        mobile: mobile_state,
        started_at: OffsetDateTime::now_utc(),
    };

    Router::new().route("/servers", get(list_servers)).route("/connect", post(connect)).route("/disconnect", post(disconnect)).route("/stats", get(get_stats)).route("/user", get(get_user)).with_state(state)
}