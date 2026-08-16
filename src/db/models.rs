use serde::{Deserialize, Serialize};
use uuid::Uuid;
use chrono::{DateTime, Utc};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Node {
    #[sqlx(try_from = "String")]
    pub id: Uuid,
    pub node_type: String,
    pub address: String,
    #[sqlx(try_from = "i64")]
    pub port: u16,
    pub uuid: String,
    pub flow: Option<String>,
    #[sqlx(try_from = "i64")]
    pub tls: bool,
    pub ws_path: Option<String>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub last_check: DateTime<Utc>,
    #[sqlx(try_from = "i64")]
    pub kill_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeConfig {
    pub address: String,
    pub port: u16,
    pub uuid: String,
    pub flow: Option<String>,
    pub security: String,
    pub ws_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KillEvent {
    pub node_id: Uuid,
    pub reason: String,
    pub timestamp: DateTime<Utc>,
}