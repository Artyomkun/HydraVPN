use serde::{Deserialize, Serialize};
use anyhow::Result;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HydraConfig {
    pub version: String,
    pub api: ApiConfig,
    pub performance: PerformanceConfig,
    pub relocation: RelocationConfigFile,
    pub security: SecurityConfig,
    pub logging: LoggingConfig,
    pub wireguard: WireGuardConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApiConfig {
    pub port: u16,
    pub host: String,
    pub enable_cors: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PerformanceConfig {
    pub max_connections: usize,
    pub max_proxies: usize,
    pub connection_timeout: u64,
    pub keep_alive: u64,
    pub tcp_nodelay: bool,
    pub tcp_fastopen: bool,
    pub backlog: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RelocationConfigFile {
    pub enabled: bool,
    pub max_per_minute: u32,
    pub min_lifetime: u64,
    pub kill_threshold: u32,
    pub cooldown: u64,
    pub max_attempts: u32,
    pub address_strategy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecurityConfig {
    pub rate_limit: u32,
    pub ip_blacklist: Vec<String>,
    pub tls_enabled: bool,
    pub cert_path: String,
    pub key_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LoggingConfig {
    pub level: String,
    pub file: String,
    pub max_size: u64,
    pub max_files: u32,
}

impl HydraConfig {
    pub async fn load(path: &str) -> Result<Self> {
        let safe_file: strict_path::StrictPath<()> = strict_path::StrictPath::with_boundary(".")?.strict_join(path)?;
        let content: String = safe_file.read_to_string()?;
        let config: HydraConfig = toml::from_str(&content)?;
        Ok(config)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WireGuardConfig {
    pub users: Vec<WireGuardUserConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WireGuardUserConfig {
    pub id: String,
    pub public_key: String,
    pub private_key: String,
    pub allowed_ips: Vec<String>,
    pub endpoint: Option<String>,
    pub is_decoy: bool,
}