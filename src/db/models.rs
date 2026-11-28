use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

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
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_check: OffsetDateTime,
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
    #[serde(with = "time::serde::rfc3339")]
    pub timestamp: OffsetDateTime,
}