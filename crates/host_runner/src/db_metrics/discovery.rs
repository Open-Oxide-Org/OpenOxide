//! Finds the database containers the panel deployed, from Docker's own description of them.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use os::docker::{ContainerInspect, NetworkInspect};
use wasm_monitor::docker_stats::Container;

use crate::capabilities::{docker, exec::Policy};
use crate::db_studio::discover::{container_target, image_engine};
use crate::db_studio::{DbEngine, DbTarget};

const SWARM_SERVICE_LABEL: &str = "com.docker.swarm.service.name";
const GATEWAY_NETWORK: &str = "docker_gwbridge";
/// The network standalone deployments join.
const PANEL_NETWORK: &str = "openoxide";

/// One database container and the way to it from this host.
#[derive(Clone)]
pub struct Database {
    pub name: String,
    pub target: DbTarget,
    /// False when the container cannot be asked for statistics.
    pub reachable: bool,
}

/// The panel service a container belongs to: `openoxide-svc-{id}` (with a Swarm task suffix),
/// a compose container `{id}-{service}-{n}` or a stack task `{id}_{service}.{slot}.{task}`.
pub fn owner_id(name: &str) -> Option<u64> {
    if let Some(rest) = name.strip_prefix("openoxide-svc-") {
        return rest.split('_').next()?.parse().ok();
    }
    let digits = name.find(|c: char| !c.is_ascii_digit())?;
    let rest = &name[digits..];
    let compose = rest.starts_with('-') && name.matches('-').count() >= 2;
    let stack = rest.starts_with('_') && rest.contains('.');
    (compose || stack).then(|| name[..digits].parse().ok())?
}

/// `None` unless the container runs a database whose metrics are collected.
pub fn database(name: &str, inspect: &ContainerInspect, gateway: Option<&NetworkInspect>) -> Option<Database> {
    owner_id(name)?;
    let engine = image_engine(&inspect.config.image)?;
    if !matches!(
        engine,
        DbEngine::Postgres | DbEngine::Redis | DbEngine::MongoDb | DbEngine::LibSql
    ) {
        return None;
    }
    let mut target = container_target(engine, inspect);
    let mut reachable = true;
    // libSQL reports statistics on its admin port only.
    if engine == DbEngine::LibSql {
        match admin_port(inspect) {
            Some(port) => target.port = port,
            None => reachable = false,
        }
    }
    match address(inspect, gateway) {
        Some(host) => target.host = host,
        None => reachable = false,
    }
    Some(Database {
        name: name.to_string(),
        target,
        reachable,
    })
}

fn admin_port(inspect: &ContainerInspect) -> Option<u16> {
    let words: Vec<&str> = inspect
        .args
        .iter()
        .flat_map(|argument| argument.split_whitespace())
        .collect();
    let flag = words
        .windows(2)
        .find(|pair| pair[0] == "--admin-listen-addr")
        .map(|pair| pair[1])
        .or_else(|| words.iter().find_map(|word| word.strip_prefix("--admin-listen-addr=")));
    let variable = inspect
        .config
        .env
        .iter()
        .find_map(|entry| entry.strip_prefix("SQLD_ADMIN_LISTEN_ADDR="));
    flag.or(variable)?.rsplit(':').next()?.parse().ok()
}

/// Where this host reaches the container. A Swarm task's overlay addresses are not routed to it.
fn address(inspect: &ContainerInspect, gateway: Option<&NetworkInspect>) -> Option<String> {
    let networks = &inspect.network_settings.networks;
    if networks.contains_key("host") {
        return Some("127.0.0.1".into());
    }
    let ip = |name: &str| {
        networks
            .get(name)
            .and_then(|network| network["IPAddress"].as_str())
            .filter(|address| !address.is_empty())
    };
    let found = if inspect.config.labels.contains_key(SWARM_SERVICE_LABEL) {
        gateway
            .and_then(|gateway| gateway.containers.get(&inspect.id))
            .and_then(|endpoint| endpoint["IPv4Address"].as_str())
            .and_then(|address| address.split('/').next())
            .or_else(|| ip("bridge"))
    } else {
        ip(PANEL_NETWORK).or_else(|| networks.keys().find_map(|name| ip(name)))
    };
    found.map(str::to_string)
}

/// Containers inspected at once, so that hung ones do not use up the time of the others.
const PARALLEL_INSPECTS: usize = 6;

/// The databases among `containers`, skipping whatever Docker cannot describe in time.
pub fn discover(policy: &Policy, socket: &str, containers: &[Container], deadline: Instant) -> Vec<Database> {
    let owned: Vec<(&str, &Container)> = containers
        .iter()
        .filter_map(|container| {
            let name = container.names.first()?.trim_start_matches('/');
            owner_id(name)?;
            Some((name, container))
        })
        .collect();
    let next = AtomicUsize::new(0);
    let inspect_some = || {
        let mut found = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some((name, container)) = owned.get(at) else {
                return found;
            };
            let inspect = docker::inspect::<ContainerInspect>(policy, socket, container, deadline, &|| false);
            if let Ok(inspect) = inspect
                && image_engine(&inspect.config.image).is_some()
            {
                found.push((at, *name, inspect));
            }
        }
    };
    let mut inspected: Vec<_> = crate::parallel::run(PARALLEL_INSPECTS.min(owned.len()), inspect_some)
        .into_iter()
        .flatten()
        .collect();
    inspected.sort_by_key(|(at, ..)| *at);
    if inspected.is_empty() {
        return Vec::new();
    }
    let gateway: Option<NetworkInspect> = docker::network(policy, socket, GATEWAY_NETWORK, deadline).ok();
    inspected
        .into_iter()
        .filter_map(|(_, name, inspect)| database(name, &inspect, gateway.as_ref()))
        .collect()
}
