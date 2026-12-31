//! Publishing a route on the machine whose proxy serves it.

use os::docker::DockerCli;
use os::docker::query::filter::ContainerFilter;

use crate::prelude::*;
use crate::services::deploy::common::ensure_network;
use crate::services::deploy::compose::stack_services;
use crate::services::deploy::container::connect_network;
use crate::services::deploy::proxy::{attention, write_route};
use crate::tasks::deploy::application::NetworkOutcome;
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::compose::ComposeFiles;
use crate::tasks::deploy::routes::{PublishRoutesReport, RoutePlan, RouteTargets, RouteUpstream};

/// Writes nothing unless the proxy is sound and every upstream was found.
pub(crate) async fn publish_routes(plan: RoutePlan) -> Result<PublishRoutesReport, String> {
    let os = ctx::os();
    let cli = os.cli();
    let docker = cli.docker();
    let RoutePlan {
        publication,
        targets,
        bridge,
        attach,
    } = plan;

    if let Some(bridge) = &bridge {
        ensure_network(&docker, bridge).await?;
    }
    if let Some(check) = &publication.proxy
        && let Some(reason) = attention(&cli, check).await
    {
        return Ok(PublishRoutesReport::NeedsPanel { reason });
    }
    let attach_error = match &attach {
        Some(attach) => connect_network(&docker, &attach.network, &attach.container).await.err(),
        None => None,
    };

    let mut networks = Vec::new();
    let mut off_overlay = Vec::new();
    // Placeholder and the container that takes its place.
    let mut resolved: Vec<(String, String)> = Vec::new();
    match targets {
        RouteTargets::Nothing => {}
        RouteTargets::Container { name } => {
            for network in &publication.networks {
                emit::step(format!("Connecting {name} to {network}"));
                let error = connect_network(&docker, network, &name).await.err();
                networks.push(NetworkOutcome {
                    network: network.clone(),
                    error,
                });
            }
        }
        RouteTargets::Compose { files, upstreams } => {
            let found = compose_upstreams(&docker, &files, &upstreams).await?;
            let Some(found) = found else {
                return Ok(unresolved());
            };
            for (placeholder, container) in found {
                join(&docker, &publication.networks, &container).await?;
                resolved.push((placeholder, container));
            }
        }
        RouteTargets::Stack {
            stack,
            overlay,
            dns,
            upstreams,
        } => {
            let services = match dns {
                true => stack_services(&docker, &stack)
                    .await
                    .map_err(|error| format!("docker stack services failed: {error}"))?,
                false => Vec::new(),
            };
            for upstream in upstreams {
                let service = match &upstream.service {
                    Some(wanted) => services.iter().find(|name| **name == format!("{stack}_{wanted}")),
                    None => services.first().filter(|_| services.len() == 1),
                };
                if let Some(service) = service {
                    if !on_overlay(&docker, &overlay, service).await {
                        off_overlay.push(service.clone());
                    }
                    resolved.push((upstream.placeholder, service.clone()));
                    continue;
                }
                let Some(container) = stack_task(&docker, &stack, upstream.service.as_deref()).await? else {
                    return Ok(unresolved());
                };
                join(&docker, &publication.networks, &container).await?;
                resolved.push((upstream.placeholder, container));
            }
        }
    }

    let config = publication.config.map(|config| {
        let mut text = config.expose().to_string();
        for (placeholder, container) in &resolved {
            text = text.replace(&format!("http://{placeholder}:"), &format!("http://{container}:"));
        }
        Secret::new(text)
    });
    emit::step("Updating domain routing");
    write_route(&cli, &publication.dir, &publication.file, config.as_ref()).await?;
    Ok(PublishRoutesReport::Published {
        networks,
        attach_error,
        off_overlay,
    })
}

fn unresolved() -> PublishRoutesReport {
    PublishRoutesReport::NeedsPanel {
        reason: "A domain's service has no running container".to_string(),
    }
}

async fn join(docker: &DockerCli, networks: &[String], container: &str) -> Result<(), String> {
    for network in networks {
        emit::step(format!("Connecting {container} to {network}"));
        connect_network(docker, network, container).await?;
    }
    Ok(())
}

/// Each placeholder with its container; `None` when one has none.
async fn compose_upstreams(
    docker: &DockerCli,
    files: &ComposeFiles,
    upstreams: &[RouteUpstream],
) -> Result<Option<Vec<(String, String)>>, String> {
    let containers = docker
        .compose()
        .ps()
        .project(&files.project)
        .file(&files.file)
        .env_file(&files.env_path)
        .list()
        .await
        .map_err(|error| format!("docker compose ps failed: {error}"))?;
    Ok(upstreams
        .iter()
        .map(|upstream| {
            let found = match &upstream.service {
                Some(wanted) => containers.iter().find(|container| &container.service == wanted),
                None => containers.first().filter(|_| containers.len() == 1),
            };
            found.map(|container| (upstream.placeholder.clone(), container.name.clone()))
        })
        .collect())
}

/// A container of the stack's running tasks on this machine.
async fn stack_task(docker: &DockerCli, stack: &str, service: Option<&str>) -> Result<Option<String>, String> {
    let (key, value) = match service {
        Some(service) => ("com.docker.swarm.service.name", format!("{stack}_{service}")),
        None => ("com.docker.stack.namespace", stack.to_string()),
    };
    let out = docker
        .containers()
        .ps()
        .filter(ContainerFilter::Label(key.into(), value))
        .format("{{.Names}}")
        .run()
        .await
        .map_err(|error| format!("docker ps failed: {error}"))?;
    Ok(out
        .stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string))
}

/// Without the shared overlay the proxy cannot resolve a Swarm service's name.
async fn on_overlay(docker: &DockerCli, overlay: &str, service: &str) -> bool {
    let (Ok(network), Ok(inspect)) = (
        docker.networks().inspect(overlay).await,
        docker.services().inspect(service).await,
    ) else {
        return false;
    };
    inspect.spec.task_template["Networks"]
        .as_array()
        .is_some_and(|networks| {
            networks
                .iter()
                .any(|attached| attached["Target"] == network.id.as_str())
        })
}
