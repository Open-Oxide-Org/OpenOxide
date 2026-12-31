//! Multi-step changes to a host's Fail2Ban.

use crate::services::fail2ban::{START_POLL_EVERY, START_POLLS, ServiceState, answers, jail_name, unban};
use crate::services::fail2ban_guard::{BanRefusal, BanWarning, Protected};
use agent_proto_macros::host_service;
use std::net::IpAddr;

use ipnet::IpNet;
use os::fail2ban::FAIL2BAN_SERVICE;
use os::service::ServiceLogsBuilder;

use crate::prelude::*;

#[host_service]
impl Fail2ban {
    /// Bans and reads the jail back, as exit codes are not to be trusted.
    #[task(BanAddress)]
    async fn ban_address(jail: String, ip: IpAddr) -> Result<String, String> {
        crate::services::fail2ban::ban(&ctx::executor(), jail_name(&jail)?, ip).await
    }

    #[task(UnbanAddress)]
    async fn unban_address(jail: String, target: IpNet) -> Result<String, String> {
        unban(&ctx::executor(), jail_name(&jail)?, target).await
    }

    #[task(SetFail2banRunning)]
    async fn set_running(running: bool) -> Result<String, String> {
        let executor = &ctx::executor();
        let service = || OsCli::new(executor).service_api().service(FAIL2BAN_SERVICE);
        if !running {
            service().disable().now().run().await.host_err()?;
            return Ok("Fail2Ban stopped.".into());
        }
        let started = service().enable().now().run().await.host_err();
        if started.is_ok() {
            // The unit is active before its socket answers.
            for _ in 0..START_POLLS {
                if answers(executor).await.host_err()? {
                    return Ok("Fail2Ban started.".into());
                }
                tokio::time::sleep(START_POLL_EVERY).await;
            }
        }
        let log = ServiceLogsBuilder::new(executor, FAIL2BAN_SERVICE.to_string(), "8")
            .run()
            .await
            .map(|output| output.stdout.trim().to_string())
            .unwrap_or_default();
        let reason = started.err().unwrap_or_else(|| "Fail2Ban did not stay up.".into());
        Err(format!("{reason}\n{log}").trim().to_string())
    }

    /// Writes `addresses` into every one of `jails`' ignore lists, on disk and in the running server,
    /// and lifts any ban they are already under.
    #[task(WhitelistAddresses)]
    async fn whitelist(jails: Vec<String>, addresses: Vec<IpAddr>) -> Result<WhitelistOutcome, String> {
        crate::services::fail2ban::whitelist(jails, addresses).await
    }

    /// Everything the Fail2Ban page shows, in one look.
    #[task(InspectFail2ban)]
    async fn inspect() -> Result<Fail2banInspection, String> {
        crate::services::fail2ban::inspect().await.host_err()
    }

    #[task(InspectFail2banJail)]
    async fn inspect_jail(jail: String) -> Result<JailInspection, String> {
        crate::services::fail2ban::inspect_jail(jail).await
    }

    /// [`ban_address`] behind its checks: the service, the jail, and that the ban cuts nobody off.
    /// `protected` is what the panel knows; the host adds its own addresses and SSH sessions.
    #[task(GuardedBan)]
    async fn guarded_ban(
        jail: String,
        ip: IpAddr,
        protected: Protected,
        ssh_port: Option<u16>,
        acknowledged: bool,
    ) -> Result<BanOutcome, String> {
        crate::services::fail2ban::guarded_ban(jail, ip, protected, ssh_port, acknowledged).await
    }

    #[task(GuardedUnban)]
    async fn guarded_unban(jail: String, target: IpNet) -> Result<BanOutcome, String> {
        crate::services::fail2ban::guarded_unban(jail, target).await
    }
}

/// How a whitelist ended: left alone for what the host's configuration says, or applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WhitelistOutcome {
    BadConfig { reason: String },
    Unavailable { reason: String },
    Applied { error: Option<String> },
}

/// A look at the host's Fail2Ban, as its commands answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fail2banInspection {
    pub service: ServiceState,
    /// `fail2ban-client --version`; absent when it is not installed.
    pub version: Option<String>,
    /// Whether the panel's package run can install it here.
    pub installable: bool,
    /// How many jails `snapshot` must hold.
    pub jails: usize,
    pub snapshot: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JailInspection {
    pub status: String,
    pub bantime: String,
    pub findtime: String,
    pub maxretry: String,
    pub ignored: String,
    pub actions: String,
}

/// How a checked ban or unban ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum BanOutcome {
    Missing,
    NotRunning,
    UnknownJail,
    Refused {
        refusal: BanRefusal,
    },
    Unconfirmed {
        warning: BanWarning,
    },
    /// The host was told; `error` is why it did not take.
    Applied {
        message: String,
        error: Option<String>,
    },
}

impl From<Result<String, String>> for BanOutcome {
    fn from(outcome: Result<String, String>) -> Self {
        let (message, error) = match outcome {
            Ok(message) => (message, None),
            Err(error) => (String::new(), Some(error)),
        };
        Self::Applied { message, error }
    }
}
