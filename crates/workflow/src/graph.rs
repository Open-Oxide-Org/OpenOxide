use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::node::{NodeConfig, NodeKind, Port};

const MAX_DELAY_SECS: u64 = 365 * 24 * 3600;
/// A run's job is given one hour, so a command cannot be allowed longer.
const MAX_COMMAND_TIMEOUT_SECS: u64 = 3600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub config: NodeConfig,
    /// A custom title shown on the card instead of the step kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the step does, in the author's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Where the editor draws the node; the runner ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub port: Port,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphError {
    #[error("The workflow needs a trigger node.")]
    NoTrigger,
    #[error("The workflow can have only one trigger node.")]
    MultipleTriggers,
    #[error("Node id {0:?} is used twice.")]
    DuplicateNode(String),
    #[error("An edge points at the unknown node {0:?}.")]
    UnknownNode(String),
    #[error("The trigger node cannot have incoming edges.")]
    TriggerHasIncoming,
    #[error("Node {node:?} has no {port:?} port.")]
    InvalidPort { node: String, port: Port },
    #[error("Node {0:?} has two edges from the same port to the same node.")]
    DuplicateEdge(String),
    #[error("The workflow has a cycle through node {0:?}.")]
    Cycle(String),
    #[error("Node {0:?} waits longer than 365 days.")]
    DelayTooLong(String),
    #[error("Node {0:?} has a command timeout over one hour.")]
    TimeoutTooLong(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowGraph {
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

impl WorkflowGraph {
    /// A graph holding only a trigger node, which a new workflow starts from.
    pub fn starter() -> Self {
        Self {
            nodes: vec![Node {
                id: "trigger".to_string(),
                config: NodeConfig::Trigger,
                name: None,
                description: None,
                position: Some(Position { x: 0.0, y: 0.0 }),
            }],
            edges: Vec::new(),
        }
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn trigger(&self) -> Option<&Node> {
        self.nodes.iter().find(|node| node.config.kind() == NodeKind::Trigger)
    }

    /// Checks the graph can run: one trigger, known nodes, valid ports and no cycle.
    pub fn validate(&self) -> Result<(), GraphError> {
        let mut seen = BTreeSet::new();
        for node in &self.nodes {
            if !seen.insert(node.id.as_str()) {
                return Err(GraphError::DuplicateNode(node.id.clone()));
            }
        }
        match self
            .nodes
            .iter()
            .filter(|node| node.config.kind() == NodeKind::Trigger)
            .count()
        {
            0 => return Err(GraphError::NoTrigger),
            1 => {}
            _ => return Err(GraphError::MultipleTriggers),
        }

        let mut edges = BTreeSet::new();
        for edge in &self.edges {
            let source = self
                .node(&edge.source)
                .ok_or_else(|| GraphError::UnknownNode(edge.source.clone()))?;
            let target = self
                .node(&edge.target)
                .ok_or_else(|| GraphError::UnknownNode(edge.target.clone()))?;
            if target.config.kind() == NodeKind::Trigger {
                return Err(GraphError::TriggerHasIncoming);
            }
            if !source.config.ports().contains(&edge.port) {
                return Err(GraphError::InvalidPort {
                    node: source.id.clone(),
                    port: edge.port,
                });
            }
            if !edges.insert((&edge.source, edge.port, &edge.target)) {
                return Err(GraphError::DuplicateEdge(edge.source.clone()));
            }
        }

        self.topological_order().map(drop)
    }

    /// Refuses delays and timeouts no run could honour. Checked where a graph enters, not by
    /// [`validate`](Self::validate), so the runner stays able to walk any graph.
    pub fn check_limits(&self) -> Result<(), GraphError> {
        for node in &self.nodes {
            match &node.config {
                NodeConfig::Delay { amount, unit } if amount.saturating_mul(unit.seconds()) > MAX_DELAY_SECS => {
                    return Err(GraphError::DelayTooLong(node.id.clone()));
                }
                NodeConfig::RunCommand { timeout_secs, .. } if *timeout_secs > MAX_COMMAND_TIMEOUT_SECS => {
                    return Err(GraphError::TimeoutTooLong(node.id.clone()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Node ids in an order where every node follows the nodes that lead to it.
    pub fn topological_order(&self) -> Result<Vec<&str>, GraphError> {
        let mut incoming: BTreeMap<&str, usize> = self.nodes.iter().map(|node| (node.id.as_str(), 0)).collect();
        for edge in &self.edges {
            if let Some(count) = incoming.get_mut(edge.target.as_str()) {
                *count += 1;
            }
        }
        // Declaration order breaks ties, so a run is the same every time.
        let mut ready: VecDeque<&str> = self
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .filter(|id| incoming[id] == 0)
            .collect();
        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(id) = ready.pop_front() {
            order.push(id);
            for edge in self.edges.iter().filter(|edge| edge.source == id) {
                if let Some(count) = incoming.get_mut(edge.target.as_str()) {
                    *count -= 1;
                    if *count == 0 {
                        ready.push_back(edge.target.as_str());
                    }
                }
            }
        }
        if order.len() == self.nodes.len() {
            return Ok(order);
        }
        let stuck = self
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .find(|id| !order.contains(id))
            .unwrap_or_default();
        Err(GraphError::Cycle(stuck.to_string()))
    }
}
