//! Makes one host match its place in the mesh, and takes it back out. The private key only ever
//! travels on a command's stdin, and every error is scrubbed of it before it is stored.

use std::time::Duration;

use host_tasks::{
    ApplyWireguard, HostTask, PreflightCheck, Secret, WireguardApplied, WireguardSetup, arm_wireguard_rollback,
    keep_wireguard, roll_back_wireguard, start_or_reload_wireguard, verify_wireguard_interface,
};
use ipnet::Ipv4Net;
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::file::FileMode;
use os::firewall::NetworkProtocol;
use os::wireguard::WireGuardConfig;

use crate::models::Server;
use crate::services::firewall::control::{self, PortOpened};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::tasks::{self, HostCallError};
use crate::services::server::{inspection, packages};
use crate::services::wireguard::plan::INTERFACE;
use crate::services::wireguard::preflight::{self, MARKER};

const UNIT: &str = "wg-quick@oxwg0";
const ROLLBACK_AFTER: Duration = Duration::from_secs(60);
const PACKAGE: &str = "wireguard-tools";

pub struct HostPlan {
    pub cidr: Ipv4Net,
    pub port: u16,
    pub address: std::net::Ipv4Addr,
    pub public_key: String,
    pub config: WireGuardConfig,
    /// The key in `config`, so it can be cut out of anything the host says back.
    pub secret: os::wireguard::WireGuardPrivateKey,
    /// Nothing of ours has run on the host yet.
    pub first_join: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ApplyError {
    /// The host could not be asked; it is tried again later.
    Unreachable(String),
    /// The host was asked and said no. What was there before is back.
    Failed(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// The panel added the firewall rule for the mesh port, so it removes it on leave.
    pub opened_port: bool,
}

pub fn redact(text: &str, secret: &str) -> String {
    let text = if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "[private key]")
    };
    text.chars().take(500).collect()
}

async fn executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

fn failure(error: &ExecError) -> String {
    inspection::failure(error)
}

pub async fn apply(server: &Server, plan: HostPlan) -> Result<Applied, ApplyError> {
    let executor = executor(server).await.map_err(ApplyError::Unreachable)?;
    let link = ServerExecutor::new(server).map_err(ApplyError::Unreachable)?;
    if let Some(applied) = in_one_task(server, &link, &executor, &plan).await {
        return applied;
    }
    let secret = plan.secret.expose().to_string();
    let scrub = |error: String| ApplyError::Failed(redact(&error, &secret));
    let os = OsCli::new(&executor);

    if plan.first_join {
        let report = preflight::run(&executor, plan.cidr, plan.port)
            .await
            .map_err(ApplyError::Unreachable)?;
        if !report.passed() {
            return Err(scrub(report.summary()));
        }
    }

    if os.has_command("wg").run().await.is_err() {
        let manager = packages::support(&executor).await.map_err(scrub)?;
        os.package(PACKAGE)
            .install()
            .manager(manager)
            .update(true)
            .yes(true)
            .run()
            .await
            .map_err(|error| scrub(format!("Could not install {PACKAGE}: {}", failure(&error))))?;
    }

    // Before the tunnel, so the first handshake is not dropped.
    let opened = control::open_port(server, &executor, plan.port, NetworkProtocol::Udp)
        .await
        .map_err(scrub)?;
    let applied = Applied {
        opened_port: opened == PortOpened::Added,
    };

    let result = activate(server, &executor, &plan).await;
    if let Err(reason) = result {
        if applied.opened_port && plan.first_join {
            let _ = control::close_port(server, &executor, plan.port, NetworkProtocol::Udp).await;
        }
        return Err(scrub(reason));
    }
    Ok(applied)
}

async fn activate(server: &Server, executor: &CommandExecutor, plan: &HostPlan) -> Result<(), String> {
    let os = OsCli::new(executor);
    let interface = os.wireguard().interface(INTERFACE);
    let had_config = preflight::exists(executor, &interface.config_path()).await?;

    // Written first, so a half finished join is still recognised as ours.
    os.dir("/etc/wireguard")
        .create()
        .with_parents()
        .run()
        .await
        .map_err(|error| failure(&error))?;
    os.file(MARKER)
        .write_stdin()
        .atomic()
        .mode(FileMode::OwnerReadWrite)
        .execute(plan.public_key.as_bytes())
        .await
        .map_err(|error| failure(&error))?;
    if had_config {
        interface.backup_config().await.map_err(|error| failure(&error))?;
    }
    interface
        .write_config(&plan.config)
        .await
        .map_err(|error| failure(&error))?;

    let started = async {
        if plan.first_join {
            arm_wireguard_rollback(executor, ROLLBACK_AFTER).await?;
        }
        start_or_reload_wireguard(executor).await?;
        verify_wireguard_interface(executor, &plan.public_key, plan.address).await?;
        verify_new_connection(server).await?;
        keep_wireguard(executor, plan.first_join).await
    }
    .await;

    if started.is_err()
        && let Err(error) = roll_back_wireguard(executor, had_config && !plan.first_join).await
    {
        tracing::warn!(%error, "Could not roll the mesh configuration back");
    }
    started
}

async fn verify_new_connection(server: &Server) -> Result<(), String> {
    control::verify(server)
        .await
        .map_err(|reason| format!("A new connection did not get through: {reason}"))
}

/// The whole tunnel armed by the host in one call, then confirmed once a new connection gets in.
/// `None` when the host cannot take the task, with nothing changed.
async fn in_one_task(
    server: &Server,
    link: &ServerExecutor,
    executor: &CommandExecutor,
    plan: &HostPlan,
) -> Option<Result<Applied, ApplyError>> {
    if !tasks::takes_tasks(link).await {
        return None;
    }
    let secret = plan.secret.expose().to_string();
    let failed = |error: String| ApplyError::Failed(redact(&error, &secret));
    if let Err(error) = plan.config.validate() {
        return Some(Err(failed(error.to_string())));
    }
    let task: HostTask = ApplyWireguard {
        setup: WireguardSetup {
            preflight: plan.first_join.then_some(PreflightCheck {
                cidr: plan.cidr,
                port: plan.port,
            }),
            config: Secret::new(plan.config.render()),
            public_key: plan.public_key.clone(),
            address: plan.address,
            first_join: plan.first_join,
            rollback_secs: ROLLBACK_AFTER.as_secs(),
        },
    }
    .into();
    let armed = match tasks::on_link(link, &task, laravel::str::random(32), &mut |_| {}).await {
        Ok(None) => return None,
        Ok(Some(report)) => report,
        Err(HostCallError::Failed(reason)) => return Some(Err(failed(reason))),
        // The host may or may not have run it; applying again is safe.
        Err(error) => return Some(Err(ApplyError::Unreachable(redact(&error.to_string(), &secret)))),
    };
    Some(confirm(server, link, executor, plan, armed).await.map_err(failed))
}

async fn confirm(
    server: &Server,
    link: &ServerExecutor,
    executor: &CommandExecutor,
    plan: &HostPlan,
    armed: serde_json::Value,
) -> Result<Applied, String> {
    let WireguardApplied { had_config } =
        serde_json::from_value(armed).map_err(|error| format!("Unreadable task report: {error}"))?;
    let restore = had_config && !plan.first_join;
    let revert = async || {
        let reverted = Host::over(Some(link), executor).wireguard().revert(restore).await;
        if let Err(error) = reverted {
            tracing::warn!(%error, "Could not roll the mesh configuration back");
        }
    };

    // Peers retry their handshake, so the port may be opened once the tunnel is up, which leaves
    // the firewall alone on a host the checks refused.
    let opened = match control::open_port(server, executor, plan.port, NetworkProtocol::Udp).await {
        Ok(opened) => opened == PortOpened::Added,
        Err(error) => {
            revert().await;
            return Err(error);
        }
    };
    let close = async || {
        if opened && plan.first_join {
            let _ = control::close_port(server, executor, plan.port, NetworkProtocol::Udp).await;
        }
    };
    if let Err(reason) = verify_new_connection(server).await {
        revert().await;
        close().await;
        return Err(reason);
    }
    let kept = Host::over(Some(link), executor)
        .wireguard()
        .confirm(plan.first_join, had_config)
        .await;
    if let Err(error) = kept {
        close().await;
        return Err(error.to_string());
    }
    Ok(Applied { opened_port: opened })
}

/// Takes the host out of the mesh. A host without the panel's marker is left alone.
pub async fn teardown(server: &Server, port: u16, close_port: bool) -> Result<(), ApplyError> {
    let executor = executor(server).await.map_err(ApplyError::Unreachable)?;
    if !preflight::exists(&executor, MARKER)
        .await
        .map_err(ApplyError::Unreachable)?
    {
        return Ok(());
    }
    let os = OsCli::new(&executor);
    let interface = os.wireguard().interface(INTERFACE);
    let failed = |error: ExecError| ApplyError::Failed(redact(&failure(&error), ""));

    // The unit may never have been enabled, and the link may already be gone.
    let _ = os.service_api().service(UNIT).disable().now().run().await;
    let _ = os.network().link(INTERFACE).delete().run().await;
    interface.delete_config().await.map_err(failed)?;
    interface.delete_backup().await.map_err(failed)?;
    if close_port {
        control::close_port(server, &executor, port, NetworkProtocol::Udp)
            .await
            .map_err(ApplyError::Failed)?;
    }
    os.file(MARKER).delete().run().await.map(drop).map_err(failed)
}
