//! Putting the mesh tunnel on a host: the checks before a first join, the rollback that undoes a
//! join nobody confirmed, and the steps between. The panel runs the same pieces for a host that
//! cannot take them as one task.

use std::net::Ipv4Addr;
use std::time::Duration;

use ipnet::{IpNet, Ipv4Net};
use os::exec::CommandExecutor;
use os::network::listening::{SocketProtocol, parse_sockets};
use os::network::{NetworkRoute, parse_addresses, parse_route_table};

use crate::prelude::*;
use crate::runtime::error::host_failure;
use crate::services::packages::package_support;
use crate::tasks::wireguard::{Preflight, ProblemCode, WireguardSetup};
use os::file::FileMode;

/// Deliberately not `wg*`, so Docker address detection never picks the mesh on its own.
pub const WIREGUARD_INTERFACE: &str = "oxwg0";
/// Says the mesh files on a host are this panel's. It holds the server's public key, nothing secret.
pub const WIREGUARD_MARKER: &str = "/etc/wireguard/oxwg0.openoxide";

const UNIT: &str = "wg-quick@oxwg0";
const ROLLBACK_UNIT: &str = "openoxide-wg-rollback";
const ROLLBACK_TIMER: &str = "openoxide-wg-rollback.timer";
const PACKAGE: &str = "wireguard-tools";

fn overlaps(left: Ipv4Net, right: Ipv4Net) -> bool {
    left.contains(&right.network()) || right.contains(&left.network())
}

/// The first route or address of a host, other than the mesh's own, that shares addresses with it.
pub fn wireguard_conflict(cidr: Ipv4Net, routes: &[NetworkRoute]) -> Option<&NetworkRoute> {
    routes
        .iter()
        .filter(|route| route.interface.as_deref() != Some(WIREGUARD_INTERFACE))
        .find(|route| match route.destination {
            IpNet::V4(used) => used.prefix_len() > 0 && overlaps(cidr, used),
            IpNet::V6(_) => false,
        })
}

/// Whether a path exists; a failure to ask is an error, not an absence.
pub async fn path_exists(executor: &CommandExecutor, path: &str) -> Result<bool, String> {
    match OsCli::new(executor).file(path).exists().run().await {
        Ok(_) => Ok(true),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(host_failure(&error)),
    }
}

/// What a host must look like before it can join. Reads only; `Err` means it could not be asked.
pub async fn wireguard_preflight(executor: &CommandExecutor, cidr: Ipv4Net, port: u16) -> Result<Preflight, String> {
    let os = OsCli::new(executor);
    let failed = |error: ExecError| host_failure(&error);
    let mut report = Preflight::default();

    let routes = os.network().route_table().run().await.map_err(failed)?.stdout;
    let addresses = os.network().addresses().run().await.map_err(failed)?.stdout;
    let links = os.network().interfaces().run().await.map_err(failed)?.stdout;

    if let Err(reason) = package_support(executor).await {
        report.problem(ProblemCode::Unsupported, reason);
    }
    report.installs_tools = os.has_command("wg").run().await.is_err();

    let ours = path_exists(executor, WIREGUARD_MARKER).await?;
    let config = os.wireguard().interface(WIREGUARD_INTERFACE).config_path();
    let link = links.lines().any(|line| {
        line.split_whitespace()
            .nth(1)
            .is_some_and(|name| name.trim_end_matches(':').split('@').next() == Some(WIREGUARD_INTERFACE))
    });
    if !ours && (link || path_exists(executor, &config).await?) {
        report.problem(
            ProblemCode::ForeignInterface,
            format!(
                "This host already has a `{WIREGUARD_INTERFACE}` interface the panel did not create. Remove it first."
            ),
        );
    }

    let mut used = parse_route_table(&routes);
    used.extend(parse_addresses(&addresses));
    if let Some(taken) = wireguard_conflict(cidr, &used) {
        report.problem(
            ProblemCode::SubnetConflict,
            format!(
                "The mesh subnet {cidr} overlaps {} on {}.",
                taken.destination,
                taken.interface.as_deref().unwrap_or("this host")
            ),
        );
    }

    if !ours {
        let listening = os.network().listen_ports_detailed().run().await.map_err(failed)?.stdout;
        let udp: Vec<u16> = parse_sockets(&listening)
            .into_iter()
            .filter(|socket| matches!(socket.protocol, SocketProtocol::Udp))
            .map(|socket| socket.port)
            .collect();
        if udp.contains(&port) {
            report.suggested_port = (port.saturating_add(1)..=u16::MAX).find(|next| !udp.contains(next));
            report.problem(
                ProblemCode::PortInUse,
                format!("UDP port {port} is already in use on this host."),
            );
        }
    }

    Ok(report)
}

/// The link goes away by itself unless the panel gets back in and stops the timer.
pub async fn arm_wireguard_rollback(executor: &CommandExecutor, after: Duration) -> Result<(), String> {
    let os = OsCli::new(executor);
    // A timer left by an earlier attempt would keep the new one from being created.
    let _ = os.service_api().service(ROLLBACK_TIMER).stop().run().await;
    let delete = os.network().link(WIREGUARD_INTERFACE).delete();
    let (program, args) = delete.command();
    os.service_api()
        .transient(ROLLBACK_UNIT, program)
        .args(args.iter().cloned())
        .on_active(after)
        .collect()
        .run()
        .await
        .map(drop)
        .map_err(|error| {
            format!(
                "Nothing was started: no rollback timer could be set ({})",
                host_failure(&error)
            )
        })
}

/// A running tunnel is reloaded in place, so its other peers never drop.
pub async fn start_or_reload_wireguard(executor: &CommandExecutor) -> Result<(), String> {
    let os = OsCli::new(executor);
    let running = os.service_api().service(UNIT).running().run().await.is_ok();
    let unit = os.service_api().service(UNIT);
    let action = if running { unit.reload() } else { unit.start() };
    action.run().await.map(drop).map_err(|error| host_failure(&error))
}

/// Whether the tunnel runs as planned, as the host itself sees it.
pub async fn verify_wireguard_interface(
    executor: &CommandExecutor,
    public_key: &str,
    address: Ipv4Addr,
) -> Result<(), String> {
    let os = OsCli::new(executor);
    let running = os
        .wireguard()
        .interface(WIREGUARD_INTERFACE)
        .public_key()
        .await
        .map_err(|error| host_failure(&error))?;
    if running != public_key {
        return Err("The tunnel is not running with the expected key.".into());
    }
    let addresses = os
        .network()
        .ip(WIREGUARD_INTERFACE)
        .run()
        .await
        .map_err(|error| host_failure(&error))?;
    if !addresses.stdout.contains(&format!("inet {address}/")) {
        return Err("The tunnel does not have its mesh address.".into());
    }
    Ok(())
}

/// Keeps a verified tunnel: stops the rollback of a first join and starts it on every boot.
pub async fn keep_wireguard(executor: &CommandExecutor, first_join: bool) -> Result<(), String> {
    let os = OsCli::new(executor);
    if first_join {
        os.service_api()
            .service(ROLLBACK_TIMER)
            .stop()
            .run()
            .await
            .map_err(|error| format!("Could not stop the rollback timer: {}", host_failure(&error)))?;
    }
    os.service_api()
        .service(UNIT)
        .enable()
        .run()
        .await
        .map_err(|error| host_failure(&error))?;
    let _ = os.wireguard().interface(WIREGUARD_INTERFACE).delete_backup().await;
    Ok(())
}

/// Puts back what was there, or removes everything when this was the first join.
pub async fn roll_back_wireguard(executor: &CommandExecutor, restore: bool) -> Result<(), String> {
    let os = OsCli::new(executor);
    let interface = os.wireguard().interface(WIREGUARD_INTERFACE);
    if restore {
        return match interface.restore_backup().await {
            Ok(()) => start_or_reload_wireguard(executor).await,
            Err(error) => Err(host_failure(&error)),
        };
    }
    let _ = os.service_api().service(UNIT).disable().now().run().await;
    let _ = os.network().link(WIREGUARD_INTERFACE).delete().run().await;
    let _ = interface.delete_backup().await;
    let removed = interface.delete_config().await.map_err(|error| host_failure(&error));
    let _ = os.file(WIREGUARD_MARKER).delete().run().await;
    let _ = os.service_api().service(ROLLBACK_TIMER).stop().run().await;
    removed
}

/// [`roll_back_wireguard`], saying so when it could not.
pub(crate) async fn undo(executor: &CommandExecutor, restore: bool) {
    if let Err(error) = roll_back_wireguard(executor, restore).await {
        emit::step(format!("Warning: could not roll the mesh configuration back: {error}"));
    }
}

/// Checks, installs, writes and starts the tunnel, leaving a first join's rollback armed. Returns
/// whether there was a configuration before.
pub(crate) async fn arm(setup: WireguardSetup) -> Result<bool, String> {
    let executor = ctx::executor();
    let os = OsCli::new(&executor);
    emit::progress(0, 3);
    if let Some(check) = setup.preflight {
        emit::step("Checking the host");
        let report = wireguard_preflight(&executor, check.cidr, check.port).await?;
        if !report.passed() {
            return Err(report.summary());
        }
    }
    if os.has_command("wg").run().await.is_err() {
        emit::step(format!("Installing {PACKAGE}"));
        let manager = package_support(&executor).await?;
        os.package(PACKAGE)
            .install()
            .manager(manager)
            .update(true)
            .yes(true)
            .run()
            .await
            .map_err(|error| format!("Could not install {PACKAGE}: {}", host_failure(&error)))?;
    }
    emit::progress(1, 3);

    let interface = os.wireguard().interface(WIREGUARD_INTERFACE);
    let had_config = path_exists(&executor, &interface.config_path()).await?;
    emit::step("Writing the tunnel configuration");
    // Written first, so a half finished join is still recognised as ours.
    os.dir("/etc/wireguard")
        .create()
        .with_parents()
        .run()
        .await
        .map_err(|error| host_failure(&error))?;
    os.file(WIREGUARD_MARKER)
        .write_stdin()
        .atomic()
        .mode(FileMode::OwnerReadWrite)
        .execute(setup.public_key.as_bytes())
        .await
        .map_err(|error| host_failure(&error))?;
    if had_config {
        interface.backup_config().await.map_err(|error| host_failure(&error))?;
    }
    os.file(interface.config_path())
        .write_stdin()
        .atomic()
        .mode(FileMode::OwnerReadWrite)
        .execute(setup.config.expose().as_bytes())
        .await
        .map_err(|error| host_failure(&error))?;
    emit::progress(2, 3);

    let started = async {
        if setup.first_join {
            arm_wireguard_rollback(&executor, Duration::from_secs(setup.rollback_secs)).await?;
        }
        emit::step("Starting the tunnel");
        start_or_reload_wireguard(&executor).await?;
        verify_wireguard_interface(&executor, &setup.public_key, setup.address).await
    }
    .await;
    if let Err(reason) = started {
        undo(&executor, had_config && !setup.first_join).await;
        return Err(reason);
    }
    emit::progress(3, 3);
    Ok(had_config)
}
