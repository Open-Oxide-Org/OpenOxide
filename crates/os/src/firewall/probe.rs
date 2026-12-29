//! The raw answers one look at a host's firewall needs, gathered where the firewall is so that a
//! remote caller needs one round trip. What they mean is the caller's business.

use futures_util::future::try_join_all;
use serde::{Deserialize, Serialize};

use super::{FIREWALLD_NOT_RUNNING, FirewallBackend};
use crate::OsCli;
use crate::exec::{CommandExecutor, ExecError, ExecResult};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallProbe {
    /// `ufw status verbose`, when ufw is installed.
    pub ufw_status: Option<String>,
    /// `ufw show added`, when ufw is the firewall that decides.
    pub ufw_added: Option<String>,
    pub firewalld_active: bool,
    /// When firewalld is the firewall that decides.
    pub firewalld: Option<FirewalldProbe>,
    /// When neither front end is installed.
    pub iptables: Option<String>,
    /// Absent when the host would not say.
    pub sshd_config: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewalldProbe {
    pub default_zone: String,
    /// Zone name and its listing, the default zone first.
    pub zones: Vec<(String, String)>,
}

/// The zone names of `firewall-cmd --get-active-zones`.
pub fn parse_active_zones(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// firewalld answers 252 while it is stopped, which is a state rather than a failure.
async fn firewalld_running(cli: &OsCli<'_>) -> ExecResult<bool> {
    match cli.firewall().firewalld().state().run().await {
        Ok(_) => Ok(true),
        Err(ExecError::CommandFailed {
            code: Some(FIREWALLD_NOT_RUNNING),
            ..
        }) => Ok(false),
        Err(error) => Err(error),
    }
}

async fn firewalld(cli: &OsCli<'_>, running: bool) -> ExecResult<FirewalldProbe> {
    let firewalld = cli.firewall().firewalld();
    let (default_zone, active) = tokio::try_join!(
        async {
            match running {
                true => firewalld.default_zone().run().await,
                false => firewalld.offline_default_zone().run().await,
            }
        },
        async {
            match running {
                true => Ok(firewalld.active_zones().run().await?.stdout),
                false => Ok(String::new()),
            }
        },
    )?;
    let default_zone = default_zone.stdout.trim().to_string();
    let mut names = vec![default_zone.clone()];
    names.extend(
        parse_active_zones(&active)
            .into_iter()
            .filter(|name| *name != default_zone),
    );
    let listings = try_join_all(names.iter().map(async |name| match running {
        true => firewalld.list(name).permanent(false).run().await,
        false => firewalld.offline_list(name).run().await,
    }))
    .await?;
    Ok(FirewalldProbe {
        default_zone,
        zones: names
            .into_iter()
            .zip(listings)
            .map(|(name, listing)| (name, listing.stdout))
            .collect(),
    })
}

pub async fn probe(executor: &CommandExecutor) -> ExecResult<FirewallProbe> {
    let cli = OsCli::new(executor);
    let (has_ufw, has_firewalld) = tokio::join!(cli.has_command("ufw").run(), cli.has_command("firewall-cmd").run());
    let (has_ufw, has_firewalld) = (has_ufw.is_ok(), has_firewalld.is_ok());
    let (ufw_status, firewalld_active) = tokio::try_join!(
        async {
            match has_ufw {
                true => Ok(Some(cli.firewall().inspect(FirewallBackend::Ufw).run().await?.stdout)),
                false => Ok(None),
            }
        },
        async { Ok::<_, ExecError>(has_firewalld && firewalld_running(&cli).await?) },
    )?;
    let ufw_active = ufw_status
        .as_deref()
        .is_some_and(|status| status.contains("Status: active"));
    let mut probe = FirewallProbe {
        ufw_status,
        firewalld_active,
        ..FirewallProbe::default()
    };

    let backend = async {
        // The one that is running decides; with neither running, ufw is preferred.
        if probe.ufw_status.is_some() && (ufw_active || !firewalld_active) {
            probe.ufw_added = Some(cli.firewall().ufw().show_added().run().await?.stdout);
        } else if has_firewalld {
            probe.firewalld = Some(firewalld(&cli, firewalld_active).await?);
        } else if cli.has_command("iptables").run().await.is_ok() {
            let output = cli.firewall().inspect(FirewallBackend::Iptables).run().await?;
            probe.iptables = Some(output.stdout);
        }
        Ok::<_, ExecError>(())
    };
    let (backend, sshd_config) = tokio::join!(backend, cli.system().sshd_config().run());
    backend?;
    probe.sshd_config = sshd_config.ok().map(|output| output.stdout);
    Ok(probe)
}
