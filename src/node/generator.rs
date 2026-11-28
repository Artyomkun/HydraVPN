use crate::db::models::{Node, NodeConfig};
use rand::RngExt;
use std::collections::HashSet;
use std::sync::Mutex;
use uuid::Uuid;

pub const DEFAULT_ADDRESS: &str = "192.168.0.139";
pub const DEFAULT_REAL_PORT: u16 = 8443;
pub const DEFAULT_DECOY_PORT_START: u16 = 8444;

pub const WS_PATHS: &[&str] = &["/decoy", "/fake", "/mask", "/shadow", "/ghost"];
pub const ALTERNATE_IPS: &[&str] = &["192.168.0.139", "10.0.0.1", "172.16.0.1"];

pub const NODE_TYPE_REAL: &str = "real";
pub const NODE_TYPE_DECOY: &str = "decoy";
pub const NODE_STATUS_ACTIVE: &str = "active";
pub const SECURITY_TLS: &str = "tls";
pub const SECURITY_NONE: &str = "none";

#[derive(Debug)]
pub struct NodeGenerator {
    real_count: u32,
    decoy_multiplier: u32,
    available_ports: Vec<u16>,
    used_ports: Mutex<HashSet<u16>>,
}

impl NodeGenerator {
    pub fn new() -> Self {
        Self {
            real_count: 1,
            decoy_multiplier: 5,
            available_ports: (8000..9000).chain(10000..20000).collect(),
            used_ports: Mutex::new(HashSet::new()),
        }
    }

    pub fn real_count(&self) -> u32 {
        self.real_count
    }

    pub fn decoy_multiplier(&self) -> u32 {
        self.decoy_multiplier
    }

    pub fn generate_real_node(&self, base_port: u16) -> Node {
        let now = time::OffsetDateTime::now_utc();
        Node {
            id: Uuid::new_v4(),
            node_type: NODE_TYPE_REAL.to_string(),
            address: DEFAULT_ADDRESS.to_string(),
            port: base_port,
            uuid: Uuid::new_v4().to_string(),
            flow: Some("xtls-rprx-vision".to_string()),
            tls: true,
            ws_path: None,
            status: NODE_STATUS_ACTIVE.to_string(),
            created_at: now,
            last_check: now,
            kill_count: 0,
        }
    }

    pub fn generate_decoy_nodes(&self, count: u32, base_port: u16) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::with_capacity(count as usize);
        let mut rng: rand::prelude::ThreadRng = rand::rng();
        let now: time::OffsetDateTime = time::OffsetDateTime::now_utc();

        for i in 0..count {
            let offset: u16 = u16::try_from(i.saturating_add(1)).unwrap_or(u16::MAX);
            let port: u16 = base_port.saturating_add(offset);
            let path: String = WS_PATHS[rng.random_range(0..WS_PATHS.len())].to_string();

            nodes.push(Node {
                id: Uuid::new_v4(),
                node_type: NODE_TYPE_DECOY.to_string(),
                address: DEFAULT_ADDRESS.to_string(),
                port,
                uuid: Uuid::new_v4().to_string(),
                flow: None,
                tls: false,
                ws_path: Some(path),
                status: NODE_STATUS_ACTIVE.to_string(),
                created_at: now,
                last_check: now,
                kill_count: 0,
            });
        }
        nodes
    }

    pub fn generate_initial_set(&self, count: u32) -> Vec<Node> {
        let real_count: u32 = self.real_count.min(count);
        let remaining: u32 = count.saturating_sub(real_count);
        let decoy_count: u32 = (remaining as u64 * self.decoy_multiplier as u64).min(u32::MAX as u64) as u32;

        let total_capacity: usize = (real_count as usize).saturating_add(decoy_count as usize);
        let mut nodes: Vec<Node> = Vec::with_capacity(total_capacity);

        for _ in 0..real_count {
            let port: u16 = self.alloc_port(DEFAULT_REAL_PORT).expect("no free ports available for real node");
            nodes.push(self.generate_real_node(port));
        }

        if decoy_count > 0 {
            let mut decoys: Vec<Node> = self.generate_decoy_nodes(decoy_count, DEFAULT_DECOY_PORT_START);
            for decoy in &mut decoys {
                decoy.port = self.alloc_port(decoy.port).expect("no free ports available for decoy node");
            }
            nodes.extend(decoys);
        }

        nodes
    }

    pub fn regenerate_dead_node(&self, dead_node: &Node) -> Node {
        self.release_port(dead_node.port);
        let port: u16 = self.get_free_port().expect("no free ports available to regenerate node");

        let mut new_node: Node = if dead_node.node_type == NODE_TYPE_REAL {
            self.generate_real_node(port)
        } else {
            self.generate_decoy_nodes(1, port).into_iter().next().unwrap()
        };

        new_node.port = port;
        new_node.address = self.generate_new_address();
        new_node
    }

    pub fn release_port(&self, port: u16) {
        let mut used: std::sync::MutexGuard<'_, HashSet<u16>> = self.used_ports.lock().expect("used_ports mutex poisoned");
        used.remove(&port);
    }

    fn generate_new_address(&self) -> String {
        let mut rng: rand::prelude::ThreadRng = rand::rng();
        ALTERNATE_IPS[rng.random_range(0..ALTERNATE_IPS.len())].to_string()
    }

    fn get_free_port(&self) -> Option<u16> {
        let mut rng: rand::prelude::ThreadRng = rand::rng();
        let mut used: std::sync::MutexGuard<'_, HashSet<u16>> = self.used_ports.lock().expect("used_ports mutex poisoned");
        let available_len: usize = self.available_ports.len();
        if available_len == 0 {
            return None;
        }

        let max_attempts: usize = available_len.saturating_mul(2);
        for _ in 0..max_attempts {
            let idx: usize = rng.random_range(0..available_len);
            let port: u16 = self.available_ports[idx];
            if used.insert(port) {
                return Some(port);
            }
        }

        for &port in &self.available_ports {
            if used.insert(port) {
                return Some(port);
            }
        }

        None
    }

    fn alloc_port(&self, preferred: u16) -> Option<u16> {
        {
            let mut used: std::sync::MutexGuard<'_, HashSet<u16>> = self.used_ports.lock().expect("used_ports mutex poisoned");
            if used.insert(preferred) {
                return Some(preferred);
            }
        }
        self.get_free_port()
    }
}

impl Default for NodeGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl Node {
    pub fn to_client_config(&self) -> NodeConfig {
        NodeConfig {
            address: self.address.clone(),
            port: self.port,
            uuid: self.uuid.clone(),
            flow: self.flow.clone(),
            security: if self.tls {
                SECURITY_TLS.to_string()
            } else {
                SECURITY_NONE.to_string()
            },
            ws_path: self.ws_path.clone(),
        }
    }
}