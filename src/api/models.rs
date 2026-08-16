use serde::{Deserialize, Serialize};
use uuid::Uuid;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeResponse {
    pub id: Uuid,
    pub node_type: String,
    pub address: String,
    pub port: u16,
    pub uuid: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub kill_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelocateRequest {
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelocateResponse {
    pub node_id: Uuid,
    pub old_address: String,
    pub old_port: u16,
    pub new_address: String,
    pub new_port: u16,
    pub new_uuid: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStatus {
    pub version: String,
    pub uptime: u64,
    pub active_connections: u32,
    pub total_nodes: u32,
    pub active_nodes: u32,
    pub killed_nodes: u32,
    pub total_relocations: u64,
}