use crate::exec::CommandExecutor;
use crate::exec::script::IntoCommand;

pub mod admin;
pub mod allow;
mod command;
mod firewalld;
mod inspect;
mod probe;
pub mod rules;
mod spec;
mod ufw;

use admin::FirewallAdminAction;
pub use admin::FirewallAdminBuilder;
pub use allow::FirewallAllowBuilder;
pub use command::FirewallCommandBuilder;
pub use firewalld::{FIREWALLD_NOT_RUNNING, FirewalldChange, FirewalldCli, RichRule};
pub use inspect::{FirewallBackend, FirewallInspectBuilder};
pub use ipnet::IpNet;
pub use probe::{FirewallProbe, FirewalldProbe, parse_active_zones, probe};
pub use rules::FirewallRulesBuilder;
pub use spec::{FirewallRuleSpec, PortSpec, RuleAction, RuleComment, RuleSource};
pub use ufw::{UfwAddBuilder, UfwCli};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NetworkProtocol {
    Tcp,
    Udp,
}

impl NetworkProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }
}

pub struct FirewallCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> FirewallCli<'a> {
    pub fn ufw(&self) -> UfwCli<'a> {
        UfwCli {
            executor: self.executor,
        }
    }
    pub fn firewalld(&self) -> FirewalldCli<'a> {
        FirewalldCli {
            executor: self.executor,
        }
    }
    pub fn allow_port(&self, port: impl IntoCommand) -> FirewallAllowBuilder<'a> {
        FirewallAllowBuilder::new(self.executor, port)
    }
    pub fn rules(&self) -> FirewallRulesBuilder<'a> {
        FirewallRulesBuilder::new(self.executor)
    }
    pub fn inspect(&self, backend: FirewallBackend) -> FirewallInspectBuilder<'a> {
        FirewallInspectBuilder::new(self.executor, backend)
    }
    pub fn reload(&self) -> FirewallAdminBuilder<'a> {
        FirewallAdminBuilder::new(self.executor, FirewallAdminAction::Reload)
    }
    pub fn enable(&self) -> FirewallAdminBuilder<'a> {
        FirewallAdminBuilder::new(self.executor, FirewallAdminAction::Enable)
    }
    pub fn disable(&self) -> FirewallAdminBuilder<'a> {
        FirewallAdminBuilder::new(self.executor, FirewallAdminAction::Disable)
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod tests;
