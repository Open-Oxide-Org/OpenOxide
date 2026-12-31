//! The mesh tunnel of one host. Opening its port and proving a new connection still gets in are the
//! panel's.

use std::net::Ipv4Addr;

use agent_proto_macros::host_service;
use ipnet::Ipv4Net;

use crate::prelude::*;
use crate::services::wireguard::{arm, keep_wireguard, undo};
use crate::tasks::deploy::common::Secret;

#[host_service]
impl Wireguard {
    /// Puts the tunnel in place and up. On a first join it takes the link down again unless
    /// confirmed in time; any failure here puts back what was there.
    #[task(ApplyWireguard)]
    async fn apply(setup: WireguardSetup) -> Result<WireguardApplied, String> {
        arm(setup).await.map(|had_config| WireguardApplied { had_config })
    }

    /// Keeps the tunnel [`apply_wireguard`] started, rolling it back when that fails.
    #[task(ConfirmWireguard)]
    async fn confirm(first_join: bool, had_config: bool) -> Result<(), String> {
        let executor = ctx::executor();
        let kept = keep_wireguard(&executor, first_join).await;
        if kept.is_err() {
            undo(&executor, had_config && !first_join).await;
        }
        kept
    }

    /// Takes back the tunnel [`apply_wireguard`] started.
    #[task(RevertWireguard)]
    async fn revert(restore: bool) -> Result<(), String> {
        undo(&ctx::executor(), restore).await;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireguardSetup {
    /// Asked of a host nothing of ours has run on yet.
    pub preflight: Option<PreflightCheck>,
    /// The rendered configuration, private key included.
    pub config: Secret,
    pub public_key: String,
    pub address: Ipv4Addr,
    pub first_join: bool,
    pub rollback_secs: u64,
}

/// What the host is checked against before a first join.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreflightCheck {
    pub cidr: Ipv4Net,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireguardApplied {
    pub had_config: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    Unsupported,
    ForeignInterface,
    SubnetConflict,
    PortInUse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub code: ProblemCode,
    pub message: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Preflight {
    pub problems: Vec<Problem>,
    /// A free port, when the asked one is taken.
    pub suggested_port: Option<u16>,
    /// Whether `wireguard-tools` still has to be installed.
    pub installs_tools: bool,
}

impl Preflight {
    pub fn passed(&self) -> bool {
        self.problems.is_empty()
    }

    pub fn summary(&self) -> String {
        self.problems
            .iter()
            .map(|problem| problem.message.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(crate) fn problem(&mut self, code: ProblemCode, message: impl Into<String>) {
        self.problems.push(Problem {
            code,
            message: message.into(),
        });
    }
}
