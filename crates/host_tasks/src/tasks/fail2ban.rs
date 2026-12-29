//! Multi-step changes to a host's Fail2Ban.

use crate::services::fail2ban::{START_POLL_EVERY, START_POLLS, answers, holds, jail_name, jail_status, unban};
use agent_proto_macros::host_service;
use std::net::IpAddr;

use ipnet::IpNet;
use os::fail2ban::{FAIL2BAN_SERVICE, parse_affected};
use os::service::ServiceLogsBuilder;

use crate::prelude::*;

#[host_service]
impl Fail2ban {
    /// Bans and reads the jail back, as exit codes are not to be trusted.
    #[task(BanAddress)]
    async fn ban_address(jail: String, ip: IpAddr) -> Result<String, String> {
        let executor = ctx::executor();
        let jail = jail_name(&jail)?;
        let output = OsCli::new(&executor)
            .fail2ban()
            .jail(jail.clone())
            .ban(ip)
            .run()
            .await
            .host_err()?;
        if !holds(&jail_status(&executor, &jail).await?, IpNet::from(ip)) {
            return Err(format!("Fail2Ban did not record the ban of {ip} in {jail}."));
        }
        Ok(match parse_affected(&output.stdout) {
            Some(0) => format!("{ip} was already banned in {jail}."),
            _ => format!("Banned {ip} in {jail}."),
        })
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
}

/// How a whitelist ended: left alone for what the host's configuration says, or applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WhitelistOutcome {
    BadConfig { reason: String },
    Unavailable { reason: String },
    Applied { error: Option<String> },
}
