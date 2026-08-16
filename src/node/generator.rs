use uuid::Uuid;
use rand::Rng;
use crate::db::models::{Node, NodeConfig};

pub struct NodeGenerator {
    real_count: u32,
    decoy_multiplier: u32,
    available_ports: Vec<u16>,
}

impl NodeGenerator {
    pub fn new() -> Self {
        Self {
            real_count: 1,
            decoy_multiplier: 5,
            available_ports: (8000..9000).chain(10000..20000).collect(),
        }
    }

    pub fn generate_real_node(&self, base_port: u16) -> Node {
        Node {
            id: Uuid::new_v4(),
            node_type: "real".to_string(),
            address: "192.168.0.139".to_string(),
            port: base_port,
            uuid: Uuid::new_v4().to_string(),
            flow: Some("xtls-rprx-vision".to_string()),
            tls: true,
            ws_path: None,
            status: "active".to_string(),
            created_at: chrono::Utc::now(),
            last_check: chrono::Utc::now(),
            kill_count: 0,
        }
    }

    pub fn generate_decoy_nodes(&self, count: u32, base_port: u16) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        let mut rng: rand::prelude::ThreadRng = rand::thread_rng();
        
        for i in 0..count {
            let port: u16 = base_port + i as u16 + 1;
            let ws_paths: Vec<&str> = vec!["/decoy", "/fake", "/mask", "/shadow", "/ghost"];
            let path: String = ws_paths[rng.gen_range(0..ws_paths.len())].to_string();
            
            nodes.push(Node {
                id: Uuid::new_v4(),
                node_type: "decoy".to_string(),
                address: "192.168.0.139".to_string(),
                port,
                uuid: Uuid::new_v4().to_string(),
                flow: None,
                tls: false,
                ws_path: Some(path),
                status: "active".to_string(),
                created_at: chrono::Utc::now(),
                last_check: chrono::Utc::now(),
                kill_count: 0,
            });
        }
        nodes
    }

    pub fn generate_initial_set(&self, count: u32) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        let real: Node = self.generate_real_node(8443);
        nodes.push(real);
        
        if count > 1 {
            let decoys: Vec<Node> = self.generate_decoy_nodes(count - 1, 8444);
            nodes.extend(decoys);
        }
        
        nodes
    }

    pub fn regenerate_dead_node(&self, dead_node: &Node) -> Node {
        let mut new_node: Node = self.generate_decoy_nodes(1, dead_node.port)[0].clone();
        new_node.address = self.generate_new_address();
        new_node.port = self.get_free_port();
        new_node
    }

    fn generate_new_address(&self) -> String {
        let ips: Vec<&str> = vec!["192.168.0.139", "10.0.0.1", "172.16.0.1"];
        let mut rng: rand::prelude::ThreadRng = rand::thread_rng();
        ips[rng.gen_range(0..ips.len())].to_string()
    }

    fn get_free_port(&self) -> u16 {
        let mut rng: rand::prelude::ThreadRng = rand::thread_rng();
        let idx: usize = rng.gen_range(0..self.available_ports.len());
        self.available_ports[idx]
    }
}

impl Node {
    pub fn to_client_config(&self) -> NodeConfig {
        NodeConfig {
            address: self.address.clone(),
            port: self.port,
            uuid: self.uuid.clone(),
            flow: self.flow.clone(),
            security: if self.tls { "tls".to_string() } else { "none".to_string() },
            ws_path: self.ws_path.clone(),
        }
    }
}