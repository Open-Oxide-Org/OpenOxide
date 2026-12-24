use std::collections::BTreeSet;

use crate::export::WorkflowExport;
use crate::graph::WorkflowGraph;
use crate::node::NodeConfig;
use crate::target::ResourceTarget;
use crate::trigger::{EventScope, WorkflowTrigger};

/// The ids of the host's resources a trigger or graph points at, so the host can check they are its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resources {
    pub servers: BTreeSet<u64>,
    pub services: BTreeSet<u64>,
    pub projects: BTreeSet<u64>,
    pub workflows: BTreeSet<u64>,
    pub channels: BTreeSet<u64>,
    pub certificates: BTreeSet<u64>,
    pub dns_zones: BTreeSet<u64>,
}

impl Resources {
    fn scope(&mut self, scope: &EventScope) {
        self.services.extend(scope.service_id);
        self.servers.extend(scope.server_id);
        self.projects.extend(scope.project_id);
    }

    fn merge(&mut self, other: Resources) {
        self.servers.extend(other.servers);
        self.services.extend(other.services);
        self.projects.extend(other.projects);
        self.workflows.extend(other.workflows);
        self.channels.extend(other.channels);
        self.certificates.extend(other.certificates);
        self.dns_zones.extend(other.dns_zones);
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl WorkflowTrigger {
    pub fn resources(&self) -> Resources {
        let mut found = Resources::default();
        match self {
            Self::DeployFinished { scope, .. }
            | Self::GitPush { scope, .. }
            | Self::ServiceDown { scope }
            | Self::BackupFailed { scope } => found.scope(scope),
            Self::ServerOffline { server_id } => found.servers.extend(*server_id),
            Self::Manual | Self::Schedule { .. } | Self::Webhook => {}
        }
        found
    }
}

impl WorkflowGraph {
    pub fn resources(&self) -> Resources {
        let mut found = Resources::default();
        for node in &self.nodes {
            match &node.config {
                NodeConfig::RunCommand { server_id, .. } => found.servers.extend(*server_id),
                NodeConfig::DeployService { service_id }
                | NodeConfig::ServiceControl { service_id, .. }
                | NodeConfig::BackupService { service_id }
                | NodeConfig::SwarmScale { service_id, .. } => {
                    found.services.insert(*service_id);
                }
                NodeConfig::Notify { channel_id, .. } => found.channels.extend(*channel_id),
                NodeConfig::RunWorkflow { workflow_id } => {
                    found.workflows.insert(*workflow_id);
                }
                NodeConfig::ResourceAction { target } => match target {
                    ResourceTarget::Certificate { id, .. } => {
                        found.certificates.insert(*id);
                    }
                    ResourceTarget::DnsZone { id, .. } => {
                        found.dns_zones.insert(*id);
                    }
                    ResourceTarget::Service { id, .. } => {
                        found.services.insert(*id);
                    }
                    ResourceTarget::PanelBackup { .. } => {}
                },
                NodeConfig::Trigger
                | NodeConfig::HttpRequest { .. }
                | NodeConfig::Condition { .. }
                | NodeConfig::Delay { .. } => {}
            }
        }
        found
    }
}

impl WorkflowExport {
    /// Everything the exported trigger and graph point at.
    pub fn resources(&self) -> Resources {
        let mut found = self.trigger.resources();
        found.merge(self.graph.resources());
        found
    }
}
