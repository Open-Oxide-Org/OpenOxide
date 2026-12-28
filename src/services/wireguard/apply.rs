//! Makes one host match its place in the mesh, and takes it back out. The private key only ever
//! travels on a command's stdin, and every error is scrubbed of it before it is stored.

use std::time::Duration;

use ipnet::Ipv4Net;
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::file::FileMode;
use os::firewall::NetworkProtocol;
use os::wireguard::WireGuardConfig;

use crate::models::Server;
use crate::services::firewall::control::{self, PortOpened};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::{inspection, packages};
use crate::services::wireguard::plan::INTERFACE;
use crate::services::wireguard::preflight::{self, MARKER};

const UNIT: &str = "wg-quick@oxwg0";
const ROLLBACK_UNIT: &str = "openoxide-wg-rollback";
const ROLLBACK_TIMER: &str = "openoxide-wg-rollback.timer";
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
            arm_rollback(executor).await?;
        }
        start_or_reload(executor).await?;
        verify(server, executor, plan).await?;
        if plan.first_join {
            os.service_api()
                .service(ROLLBACK_TIMER)
                .stop()
                .run()
                .await
                .map_err(|error| format!("Could not stop the rollback timer: {}", failure(&error)))?;
        }
        os.service_api()
            .service(UNIT)
            .enable()
            .run()
            .await
            .map_err(|error| failure(&error))?;
        Ok::<_, String>(())
    }
    .await;

    match started {
        Ok(()) => {
            let _ = interface.delete_backup().await;
            Ok(())
        }
        Err(reason) => {
            roll_back(executor, had_config && !plan.first_join).await;
            Err(reason)
        }
    }
}

/// The link goes away by itself unless the panel gets back in and stops the timer.
async fn arm_rollback(executor: &CommandExecutor) -> Result<(), String> {
    let os = OsCli::new(executor);
    // A timer left by an earlier attempt would keep the new one from being created.
    let _ = os.service_api().service(ROLLBACK_TIMER).stop().run().await;
    let delete = os.network().link(INTERFACE).delete();
    let (program, args) = delete.command();
    os.service_api()
        .transient(ROLLBACK_UNIT, program)
        .args(args.iter().cloned())
        .on_active(ROLLBACK_AFTER)
        .collect()
        .run()
        .await
        .map(drop)
        .map_err(|error| {
            format!(
                "Nothing was started: no rollback timer could be set ({})",
                failure(&error)
            )
        })
}

/// A running tunnel is reloaded in place, so its other peers never drop.
async fn start_or_reload(executor: &CommandExecutor) -> Result<(), String> {
    let os = OsCli::new(executor);
    let running = os.service_api().service(UNIT).running().run().await.is_ok();
    let unit = os.service_api().service(UNIT);
    let action = if running { unit.reload() } else { unit.start() };
    action.run().await.map(drop).map_err(|error| failure(&error))
}

async fn verify(server: &Server, executor: &CommandExecutor, plan: &HostPlan) -> Result<(), String> {
    let os = OsCli::new(executor);
    let public_key = os
        .wireguard()
        .interface(INTERFACE)
        .public_key()
        .await
        .map_err(|error| failure(&error))?;
    if public_key != plan.public_key {
        return Err("The tunnel is not running with the expected key.".into());
    }
    let addresses = os
        .network()
        .ip(INTERFACE)
        .run()
        .await
        .map_err(|error| failure(&error))?;
    if !addresses.stdout.contains(&format!("inet {}/", plan.address)) {
        return Err("The tunnel does not have its mesh address.".into());
    }
    control::verify(server)
        .await
        .map_err(|reason| format!("A new connection did not get through: {reason}"))
}

/// Puts back what was there, or removes everything when this was the first join.
async fn roll_back(executor: &CommandExecutor, restore: bool) {
    let os = OsCli::new(executor);
    let interface = os.wireguard().interface(INTERFACE);
    let outcome = if restore {
        match interface.restore_backup().await {
            Ok(()) => start_or_reload(executor).await,
            Err(error) => Err(failure(&error)),
        }
    } else {
        let _ = os.service_api().service(UNIT).disable().now().run().await;
        let _ = os.network().link(INTERFACE).delete().run().await;
        let _ = interface.delete_backup().await;
        let removed = interface.delete_config().await.map_err(|error| failure(&error));
        let _ = os.file(MARKER).delete().run().await;
        let _ = os.service_api().service(ROLLBACK_TIMER).stop().run().await;
        removed
    };
    if let Err(error) = outcome {
        tracing::warn!(%error, "Could not roll the mesh configuration back");
    }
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
