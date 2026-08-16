#[derive(Debug, Clone)]
pub enum Action {
    AddNodes(u32),
    RemoveNodes(u32),
}

pub struct NodeScaler {
    target_connections_per_node: u32,
    min_nodes: u32,
    max_nodes: u32,
}

impl NodeScaler {
    pub fn calculate_required_nodes(&self, total_connections: u32) -> u32 {
        let nodes_needed: u32 = (total_connections / self.target_connections_per_node) + 1;
        nodes_needed.clamp(self.min_nodes, self.max_nodes)
    }
    
    pub async fn auto_scale(&self, current_connections: u32, current_nodes: u32) -> Vec<Action> {
        let target: u32 = self.calculate_required_nodes(current_connections);
        let mut actions: Vec<Action> = Vec::new();
        
        if target > current_nodes {
            let to_add: u32 = target - current_nodes;
            actions.push(Action::AddNodes(to_add));
        } else if target < current_nodes {
            let to_remove: u32 = current_nodes - target;
            actions.push(Action::RemoveNodes(to_remove));
        }
        
        actions
    }
}