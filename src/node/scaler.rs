use std::cmp::Ordering;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    AddNodes(u32),
    RemoveNodes(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ScalerError {
    #[error("target_connections_per_node must be greater than 0")]
    ZeroTargetConnections,

    #[error("min_nodes ({min}) cannot be greater than max_nodes ({max})")]
    InvalidNodeBounds { min: u32, max: u32 },
}

#[derive(Debug, Clone)]
pub struct NodeScaler {
    target_connections_per_node: u32,
    min_nodes: u32,
    max_nodes: u32,
}

impl NodeScaler {
    pub fn new(
        target_connections_per_node: u32,
        min_nodes: u32,
        max_nodes: u32,
    ) -> Result<Self, ScalerError> {
        if target_connections_per_node == 0 {
            return Err(ScalerError::ZeroTargetConnections);
        }
        if min_nodes > max_nodes {
            return Err(ScalerError::InvalidNodeBounds {
                min: min_nodes,
                max: max_nodes,
            });
        }

        Ok(Self {
            target_connections_per_node,
            min_nodes,
            max_nodes,
        })
    }

    pub fn calculate_required_nodes(&self, total_connections: u32) -> u32 {
        total_connections.div_ceil(self.target_connections_per_node).clamp(self.min_nodes, self.max_nodes)
    }

    pub fn auto_scale(&self, current_connections: u32, current_nodes: u32) -> Option<Action> {
        let target = self.calculate_required_nodes(current_connections);

        match target.cmp(&current_nodes) {
            Ordering::Greater => Some(Action::AddNodes(target - current_nodes)),
            Ordering::Less => Some(Action::RemoveNodes(current_nodes - target)),
            Ordering::Equal => None,
        }
    }
}