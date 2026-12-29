//! The Advanced tab's settings for a service that runs on a Swarm.

use super::{content_hash, parse_labels, parse_networks, positive};
use crate::models::{Service, ServiceKind, ServiceMount, ServicePort};
use crate::services::deploy::engine::{Engine, Sqld};
use crate::services::deploy::plan::{ContainerPlan, SwarmPlan, memory_limit, non_blank};
use crate::services::deploy::swarm::Mount as SwarmMount;
use crate::services::deploy::swarm::settings::{
    EndpointPort, EndpointSpec, Healthcheck as SwarmHealthcheck, LogDriver, NANOS_PER_SECOND, NetworkAttachment,
    ResourceSpec, Resources, RestartPolicy as SwarmRestart, SWARM_NETWORK, SwarmSettings, UpdateConfig,
};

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
pub(super) fn attach_swarm(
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
