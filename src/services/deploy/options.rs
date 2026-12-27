//! The Advanced tab's settings, turned into what a deployment applies.

use os::docker::core::{Memory, Mount, Port};
use os::docker::handles::RestartPolicy;

use super::engine::{Engine, Sqld};
use super::plan::{ContainerPlan, DeployPlan, SwarmPlan, memory_limit, non_blank};
use super::swarm::Mount as SwarmMount;
use super::swarm::settings::{
    EndpointPort, EndpointSpec, Healthcheck as SwarmHealthcheck, LogDriver, NANOS_PER_SECOND, NetworkAttachment,
    ResourceSpec, Resources, RestartPolicy as SwarmRestart, SWARM_NETWORK, SwarmSettings, UpdateConfig,
};
use crate::models::{Service, ServiceKind, ServiceMount, ServicePort};

pub const RESTART_POLICIES: [&str; 4] = ["unless-stopped", "always", "on-failure", "no"];
pub const LOG_DRIVERS: [&str; 5] = ["json-file", "local", "journald", "syslog", "none"];

/// `docker run` settings beyond what every container gets.
#[derive(Clone, Debug, Default)]
pub struct RuntimeOptions {
    pub ports: Vec<Port>,
    pub mounts: Vec<Mount>,
    /// A volume or bind mount, whose data two containers must not open at once.
    pub stateful: bool,
    /// Host path and content, written before the container starts.
    pub files: Vec<(String, String)>,
    pub restart: Option<RestartPolicy>,
    pub stop_timeout: Option<u32>,
    pub log_driver: Option<String>,
    pub labels: Vec<(String, String)>,
    pub healthcheck: Option<Healthcheck>,
    pub memory_reservation: Option<Memory>,
    pub networks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Healthcheck {
    pub command: String,
    pub interval: u32,
    pub timeout: u32,
    pub retries: u32,
}

/// `KEY=value` per line. The panel's own labels cannot be replaced.
pub fn parse_labels(text: &str) -> Result<Vec<(String, String)>, String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| match line.split_once('=') {
            Some((key, _)) if key.trim().is_empty() || key.starts_with("openoxide.") => {
                Err(format!("Label \"{line}\" has a reserved or empty name."))
            }
            Some((key, value)) => Ok((key.trim().to_string(), value.trim().to_string())),
            None => Err(format!("Label \"{line}\" must be written as name=value.")),
        })
        .collect()
}

/// Comma or newline separated Docker network names.
pub fn parse_networks(text: &str) -> Result<Vec<String>, String> {
    text.split([',', '\n'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            let valid = name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
            valid
                .then(|| name.to_string())
                .ok_or_else(|| format!("Invalid network name \"{name}\"."))
        })
        .collect()
}

/// A name that stays inside the directory it is written to.
pub fn is_file_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Docker's volume name rules. Anything else could be read as a host path or a mount option.
pub fn is_volume_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn positive(value: i32, fallback: u32) -> u32 {
    u32::try_from(value).ok().filter(|v| *v > 0).unwrap_or(fallback)
}

fn runtime_options(service: &Service) -> Result<RuntimeOptions, String> {
    Ok(RuntimeOptions {
        restart: non_blank(&service.restart_policy)
            .map(|policy| policy.parse().unwrap_or(RestartPolicy::UnlessStopped)),
        stop_timeout: service.stop_grace_period.and_then(|s| u32::try_from(s).ok()),
        log_driver: non_blank(&service.log_driver).map(str::to_string),
        labels: parse_labels(service.container_labels.as_deref().unwrap_or_default())?,
        healthcheck: non_blank(&service.healthcheck_command).map(|command| Healthcheck {
            command: command.to_string(),
            interval: positive(service.healthcheck_interval, 30),
            timeout: positive(service.healthcheck_timeout, 10),
            retries: positive(service.healthcheck_retries, 3),
        }),
        memory_reservation: memory_limit(service.memory_reservation.as_deref())?,
        networks: parse_networks(service.custom_networks.as_deref().unwrap_or_default())?,
        ..RuntimeOptions::default()
    })
}

fn publish(row: &ServicePort) -> Result<Port, String> {
    let number = |port: i32| {
        u16::try_from(port)
            .ok()
            .filter(|port| *port > 0)
            .ok_or_else(|| format!("Invalid port {port}."))
    };
    let (host, container) = (number(row.published_port)?, number(row.target_port)?);
    Ok(match row.protocol.eq_ignore_ascii_case("UDP") {
        true => Port::udp(host, container),
        false => Port::tcp(host, container),
    })
}

fn attach_mounts(container: &mut ContainerPlan, mounts: &[ServiceMount]) {
    for row in mounts {
        let (source, target) = (row.source.as_str(), row.target.as_str());
        container.options.stateful |= row.mount_type != "file";
        let mount = match row.mount_type.as_str() {
            "file" => {
                let content = row.content.clone().unwrap_or_default();
                // Named by content, so a release that fails never rewrites the live container's file.
                let path = format!(
                    "/opt/openoxide/mounts/{}/{}-{}",
                    container.service_id,
                    row.id,
                    content_hash(&content)
                );
                container.options.files.push((path.clone(), content));
                match row.read_only {
                    true => Mount::bind_ro(path, target),
                    false => Mount::bind(path, target),
                }
            }
            "bind" if row.read_only => Mount::bind_ro(source, target),
            "bind" => Mount::bind(source, target),
            _ if row.read_only => Mount::volume(source, target).read_only(),
            _ => Mount::volume(source, target),
        };
        container.options.mounts.push(mount);
    }
}

fn content_hash(content: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(content.as_bytes());
    hash.iter().take(6).map(|byte| format!("{byte:02x}")).collect()
}

fn ns(seconds: i32) -> Option<u64> {
    u64::try_from(seconds)
        .ok()
        .filter(|s| *s > 0)
        .map(|s| s * NANOS_PER_SECOND)
}

/// Resources built from the Advanced tab's CPU/memory columns, if any are set.
fn legacy_resources(service: &Service) -> Result<Option<Resources>, String> {
    let spec = |limit: Option<&str>, cpu: Option<&str>| -> Result<Option<ResourceSpec>, String> {
        let memory = memory_limit(limit)?.map(|memory| memory.as_bytes());
        let nano = cpu
            .and_then(|cpu| cpu.trim().parse::<f64>().ok())
            .filter(|cores| cores.is_finite() && *cores > 0.0)
            .map(|cores| (cores * 1e9) as u64);
        Ok((memory.is_some() || nano.is_some()).then_some(ResourceSpec {
            nano_cpus: nano,
            memory_bytes: memory,
        }))
    };
    let limits = spec(service.memory_limit.as_deref(), service.cpu_limit.as_deref())?;
    let reservations = spec(
        service.memory_reservation.as_deref(),
        service.cpu_reservation.as_deref(),
    )?;
    Ok((limits.is_some() || reservations.is_some()).then_some(Resources { limits, reservations }))
}

/// Folds the Advanced tab's single-host settings into Swarm settings, for the sections the user
/// has not set explicitly. Explicit `swarm_settings` always win.
fn swarm_defaults(settings: &mut SwarmSettings, service: &Service, ports: &[ServicePort]) -> Result<(), String> {
    if settings.restart_policy.is_none()
        && let Some(policy) = non_blank(&service.restart_policy)
    {
        let condition = match policy {
            "no" => "none",
            "on-failure" => "on-failure",
            _ => "any",
        };
        settings.restart_policy = Some(SwarmRestart {
            condition: Some(condition.into()),
            ..SwarmRestart::default()
        });
    }
    if settings.stop_grace_period.is_none() {
        settings.stop_grace_period = service.stop_grace_period.and_then(ns);
    }
    if settings.log_driver.is_none()
        && let Some(name) = non_blank(&service.log_driver)
    {
        settings.log_driver = Some(LogDriver {
            name: name.to_string(),
            ..LogDriver::default()
        });
    }
    if settings.labels.is_none() {
        let labels = parse_labels(service.container_labels.as_deref().unwrap_or_default())?;
        if !labels.is_empty() {
            settings.labels = Some(labels.into_iter().collect());
        }
    }
    if settings.healthcheck.is_none()
        && let Some(command) = non_blank(&service.healthcheck_command)
    {
        settings.healthcheck = Some(SwarmHealthcheck {
            test: vec!["CMD-SHELL".into(), command.to_string()],
            interval: ns(positive(service.healthcheck_interval, 30) as i32),
            timeout: ns(positive(service.healthcheck_timeout, 10) as i32),
            retries: Some(u64::from(positive(service.healthcheck_retries, 3))),
            start_period: None,
        });
    }
    if settings.resources.is_none() {
        settings.resources = legacy_resources(service)?;
    }
    if settings.networks.is_none() {
        let mut names = parse_networks(service.custom_networks.as_deref().unwrap_or_default())?;
        // The panel's own network is attached by the renderer.
        names.retain(|name| name != SWARM_NETWORK);
        names.sort();
        names.dedup();
        if !names.is_empty() {
            settings.networks = Some(
                names
                    .into_iter()
                    .map(|target| NetworkAttachment {
                        target,
                        ..NetworkAttachment::default()
                    })
                    .collect(),
            );
        }
    }
    let external = external_ports(service)?;
    if settings.endpoint_spec.is_none() && !ports.is_empty() {
        settings.endpoint_spec = Some(EndpointSpec {
            mode: None,
            ports: ports
                .iter()
                // The database's own external port replaces a port row for the same target.
                .filter(|row| {
                    !external
                        .iter()
                        .any(|port| i32::from(port.target_port) == row.target_port)
                })
                .map(|row| {
                    Ok(EndpointPort {
                        protocol: Some(row.protocol.to_ascii_lowercase()).filter(|p| !p.is_empty()),
                        target_port: u16::try_from(row.target_port)
                            .map_err(|_| format!("Invalid port {}.", row.target_port))?,
                        published_port: Some(
                            u16::try_from(row.published_port)
                                .map_err(|_| format!("Invalid port {}.", row.published_port))?,
                        ),
                        publish_mode: Some(row.publish_mode.to_ascii_lowercase()).filter(|mode| !mode.is_empty()),
                    })
                })
                .collect::<Result<_, String>>()?,
        });
    }
    if !external.is_empty() {
        let spec = settings.endpoint_spec.get_or_insert_with(|| EndpointSpec {
            mode: None,
            ports: Vec::new(),
        });
        for port in external {
            if !spec.ports.iter().any(|set| set.target_port == port.target_port) {
                spec.ports.push(port);
            }
        }
    }
    Ok(())
}

/// The host ports a database asks for by itself, the same ones its standalone container publishes.
fn external_ports(service: &Service) -> Result<Vec<EndpointPort>, String> {
    if service.kind != ServiceKind::Database {
        return Ok(Vec::new());
    }
    let engine = Engine::of(service.db_kind.as_deref(), service.image.as_deref())?;
    let mut wanted = vec![(service.external_port, engine.port())];
    if matches!(engine, Engine::LibSql) {
        wanted.push((service.external_grpc_port, Sqld::GRPC_PORT));
        wanted.push((service.external_admin_port, Sqld::ADMIN_PORT));
    }
    wanted
        .into_iter()
        .filter_map(|(published, target)| Some((published?, target)))
        .map(|(published, target)| {
            let published = u16::try_from(published)
                .ok()
                .filter(|port| *port > 0)
                .ok_or("Invalid service port")?;
            Ok(EndpointPort {
                protocol: Some("tcp".into()),
                target_port: target,
                published_port: Some(published),
                publish_mode: None,
            })
        })
        .collect()
}

/// Whether tasks open files that exist on one node only; every database has a data directory there.
fn keeps_local_data(service: &Service, mounts: &[ServiceMount]) -> bool {
    service.kind == ServiceKind::Database || mounts.iter().any(|row| row.mount_type != "file")
}

/// What a deployment applies for each section left unset in `settings`.
pub fn fill_swarm_defaults(
    settings: &mut SwarmSettings,
    service: &Service,
    ports: &[ServicePort],
    mounts: &[ServiceMount],
) -> Result<(), String> {
    let local_data = keeps_local_data(service, mounts);
    settings
        .update_config
        .get_or_insert_with(|| UpdateConfig::update_default(local_data));
    settings
        .rollback_config
        .get_or_insert_with(|| UpdateConfig::rollback_default(local_data));
    swarm_defaults(settings, service, ports)
}

/// Swarm mounts: file mounts become Docker configs so they exist on every node.
fn swarm_mounts(swarm: &mut SwarmPlan, container: &ContainerPlan, rows: &[ServiceMount]) {
    if let Some((source, target)) = &container.mount {
        swarm.mounts.push(SwarmMount::Bind {
            source: source.clone(),
            target: target.clone(),
            read_only: false,
        });
    }
    for row in rows {
        match row.mount_type.as_str() {
            "file" => {
                let content = row.content.clone().unwrap_or_default();
                let name = format!("{}-file-{}-{}", swarm.stack, row.id, content_hash(&content));
                swarm.configs.push((name.clone(), content));
                swarm.mounts.push(SwarmMount::Config {
                    docker_name: name,
                    target: row.target.clone(),
                });
            }
            "bind" => swarm.mounts.push(SwarmMount::Bind {
                source: row.source.clone(),
                target: row.target.clone(),
                read_only: row.read_only,
            }),
            _ => swarm.mounts.push(SwarmMount::Volume {
                name: row.source.clone(),
                target: row.target.clone(),
                read_only: row.read_only,
            }),
        }
    }
}

/// The Swarm half of a plan: only reached when the service's `deploy_mode` is `swarm`.
fn attach_swarm(
    container: &mut ContainerPlan,
    service: &Service,
    ports: &[ServicePort],
    mounts: &[ServiceMount],
) -> Result<(), String> {
    let mut settings = service
        .swarm()
        .map_err(|e| format!("The saved Swarm settings are unreadable: {e}"))?;
    let is_database = service.kind == ServiceKind::Database;
    settings.take_replicas();
    fill_swarm_defaults(&mut settings, service, ports, mounts)?;
    let replicas = service.desired_replicas();
    let mut plan = SwarmPlan::new(container.service_id, settings, replicas, is_database);
    plan.entrypoint = container.entrypoint.iter().map(ToString::to_string).collect();
    swarm_mounts(&mut plan, container, mounts);
    container.swarm = Some(plan);
    Ok(())
}

/// Adds the service's Advanced settings, ports and mounts to a plan.
pub fn apply_options(
    plan: &mut DeployPlan,
    service: &Service,
    ports: &[ServicePort],
    mounts: &[ServiceMount],
) -> Result<(), String> {
    match plan {
        DeployPlan::App { container, .. } | DeployPlan::Image { container } | DeployPlan::Release { container } => {
            container.options = runtime_options(service)?;
            container.options.ports = ports.iter().map(publish).collect::<Result<_, _>>()?;
            attach_mounts(container, mounts);
        }
        DeployPlan::Database { container, .. } => {
            container.options.memory_reservation = memory_limit(service.memory_reservation.as_deref())?;
            container.options.networks = parse_networks(service.custom_networks.as_deref().unwrap_or_default())?;
            attach_mounts(container, mounts);
        }
        // A compose file declares its own ports and volumes; only config files are ours to write.
        DeployPlan::Compose(compose) => {
            for row in mounts.iter().filter(|row| row.mount_type == "file") {
                if !is_file_name(&row.source) {
                    return Err(format!("Invalid config file name \"{}\".", row.source));
                }
                let content = row.content.clone().unwrap_or_default();
                compose.files.push((row.source.clone(), content));
            }
            return Ok(());
        }
    }
    if service.on_swarm()
        && let DeployPlan::App { container, .. }
        | DeployPlan::Image { container }
        | DeployPlan::Release { container }
        | DeployPlan::Database { container, .. } = plan
    {
        attach_swarm(container, service, ports, mounts)?;
    }
    Ok(())
}
