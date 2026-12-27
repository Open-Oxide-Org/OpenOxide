//! Takes a deleted service off its host. Data (database files, volumes, files a stack wrote beside
//! its compose file) stays unless the caller asks for it to go.

use std::collections::HashSet;
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::docker::query::filter::{ImageFilter, VolumeFilter};
use os::exec::ExecError;

use super::plan::{compose_plan, container_name, data_dir};
use super::stack;
use crate::jobs::deploy_log::DeployLog;
use crate::models::{Server, Service, ServiceKind, SwarmTarget};
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm;

const TIMEOUT: Duration = Duration::from_secs(180);
const TASK_EXIT_POLLS: u32 = 15;
const TASK_EXIT_POLL: Duration = Duration::from_secs(1);

/// Fails only while something may still be running; leftover files are reported as warnings.
pub async fn remove_from_host(
    service: &Service,
    executor: &ServerExecutor,
    remove_volumes: bool,
) -> Result<Vec<String>, String> {
    remove_workload(service, executor, remove_volumes).await?;

    let mut warnings = Vec::new();
    let mut hosts = vec![executor.clone()];
    match target_worker(service).await {
        Ok(worker) => hosts.extend(worker),
        Err(error) => warnings.push(format!("files on the service's worker were left behind: {error}")),
    }
    for host in &hosts {
        if service.kind == ServiceKind::App
            && let Err(error) = remove_build_artifacts(&host.docker(TIMEOUT), &container_name(service.id)).await
        {
            warnings.push(error);
        }
        match remove_files(service, host, remove_volumes).await {
            Ok(kept) => warnings.extend(kept),
            Err(error) => warnings.push(error),
        }
    }
    if remove_volumes && service.runs_on_cluster() {
        warnings.extend(clear_cluster_nodes(service, executor, &hosts).await);
    }
    Ok(warnings)
}

/// Stops what a service runs on the host it is leaving. Volumes, data and files stay.
pub async fn retire_from_host(service: &Service, server: &Server) -> Result<(), String> {
    let control = match service.runs_on_cluster() {
        true => swarm::resolve(server).await?.control,
        false => server.clone(),
    };
    remove_workload(service, &ServerExecutor::new(&control)?, false).await
}

/// Removes the containers or stack. `remove_volumes` covers only what Docker ties to them.
async fn remove_workload(service: &Service, executor: &ServerExecutor, remove_volumes: bool) -> Result<(), String> {
    let docker = executor.docker(TIMEOUT);
    if service.on_swarm() && service.kind != ServiceKind::Compose {
        return remove_swarm_stack(&docker, service, executor).await;
    }
    if service.kind == ServiceKind::Compose {
        return remove_compose(&docker, service, remove_volumes).await;
    }
    let name = container_name(service.id);
    let leftovers = ["previous", "retired", "candidate"].map(|suffix| format!("{name}-{suffix}"));
    for container in leftovers.into_iter().chain([name]) {
        let mut remove = docker.container(&container).remove().force();
        // Anonymous volumes an image declares for itself.
        if remove_volumes {
            remove = remove.volumes();
        }
        remove
            .run()
            .await
            .map_err(|error| format!("removing {container} failed: {error}"))?;
    }
    Ok(())
}

/// Volumes and data dirs are local to the node that ran a task, so every node of the cluster is
/// cleared. Whatever cannot be is named, as nothing else would ever point at it again.
async fn clear_cluster_nodes(service: &Service, control: &ServerExecutor, done: &[ServerExecutor]) -> Vec<String> {
    let project = match service.kind {
        ServiceKind::Compose => match compose_plan(service, "") {
            Ok(plan) => plan.project,
            Err(error) => return vec![error],
        },
        _ => super::swarm::stack_name(service.id as i64),
    };
    let mut warnings = Vec::new();
    // The stack removal leaves named volumes on the manager and the pinned worker too.
    if service.kind != ServiceKind::Compose {
        for host in done {
            if let Err(error) = remove_stack_volumes(&host.docker(TIMEOUT), &project).await {
                warnings.push(format!("volumes of {project} were left behind: {error}"));
            }
        }
    }
    if let Err(error) = clear_other_nodes(service, control, done, &project, &mut warnings).await {
        warnings.push(format!(
            "volumes and data of {project} may be left on other cluster nodes: {error}"
        ));
    }
    warnings
}

async fn clear_other_nodes(
    service: &Service,
    control: &ServerExecutor,
    done: &[ServerExecutor],
    project: &str,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let Some(server_id) = service.server_id else {
        return Ok(());
    };
    let Some(server) = Server::find(server_id).await.map_err(|error| error.to_string())? else {
        return Ok(());
    };
    let docker = control.docker(TIMEOUT);
    let status = swarm::status(&docker).await?;
    let nodes = swarm::nodes(&docker, status.node_id.as_deref()).await?;
    let peers = server.accessible_peers().await.map_err(|error| error.to_string())?;
    let mut handled = HashSet::new();
    for node in nodes {
        if node.current {
            continue;
        }
        let Some(peer) = peers.iter().find(|peer| {
            peer.swarm_node_id.as_deref() == Some(node.id.as_str()) && peer.swarm_cluster_id == server.swarm_cluster_id
        }) else {
            warnings.push(format!(
                "volumes and data of {project} may be left on node {}, which is not a server in this panel",
                node.hostname
            ));
            continue;
        };
        // The pinned worker was cleared with the control server.
        let cleared = done.len() > 1 && peer.id == server.id;
        if cleared || !handled.insert(peer.id) {
            continue;
        }
        let cleared = async {
            let executor = ServerExecutor::new(peer)?;
            remove_stack_volumes(&executor.docker(TIMEOUT), project).await?;
            if service.kind == ServiceKind::Database {
                remove_files(service, &executor, true).await?;
            }
            Ok::<(), String>(())
        }
        .await;
        if let Err(error) = cleared {
            warnings.push(format!(
                "volumes and data of {project} were left on {}: {error}",
                peer.name
            ));
        }
    }
    Ok(())
}

async fn remove_stack_volumes(docker: &DockerCli, project: &str) -> Result<(), String> {
    let volumes = docker
        .volumes()
        .list()
        .filter(VolumeFilter::label("com.docker.stack.namespace", project))
        .list()
        .await
        .map_err(|error| format!("listing volumes failed: {error}"))?;
    for volume in volumes {
        docker
            .volumes()
            .rm(&volume.name)
            .run()
            .await
            .map_err(|error| format!("removing volume {} failed: {error}", volume.name))?;
    }
    Ok(())
}

/// Removes the Docker configs and secrets the deploys of `stack` created, except the ones in `keep`.
/// Their names carry a content hash, so every edit and rotation leaves the old one behind.
pub(crate) async fn remove_stack_objects(docker: &DockerCli, stack: &str, keep: &[String]) -> Result<(), String> {
    let stale =
        |name: &str, kind: &str| name.starts_with(&format!("{stack}-{kind}-")) && !keep.iter().any(|k| k == name);
    let mut failures = Vec::new();

    let configs = docker
        .configs()
        .list()
        .run_json()
        .await
        .map_err(|error| format!("listing Docker configs failed: {error}"))?;
    for config in configs.into_iter().filter(|config| stale(&config.name, "file")) {
        if let Err(error) = docker.configs().remove(&config.name).run().await {
            failures.push(format!("removing Docker config {} failed: {error}", config.name));
        }
    }
    let secrets = docker
        .secrets()
        .list()
        .run_json()
        .await
        .map_err(|error| format!("listing Docker secrets failed: {error}"))?;
    for secret in secrets.into_iter().filter(|secret| stale(&secret.name, "env")) {
        if let Err(error) = docker.secrets().remove(&secret.name).run().await {
            failures.push(format!("removing Docker secret {} failed: {error}", secret.name));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

/// The worker a Swarm service is pinned to, which holds its builds and data while its stack is
/// removed from a manager. Waits for its last task to go, as those still use the files.
async fn target_worker(service: &Service) -> Result<Option<ServerExecutor>, String> {
    let Some(server_id) = service
        .server_id
        .filter(|_| service.on_swarm() && service.kind != ServiceKind::Compose)
    else {
        return Ok(None);
    };
    let Some(server) = Server::find(server_id).await.map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    if !server.swarm_worker() || service.swarm_target_on(&server) != SwarmTarget::Pinned {
        return Ok(None);
    }
    let executor = ServerExecutor::new(&server)?;
    let docker = executor.docker(TIMEOUT);
    let stack = super::swarm::stack_name(service.id as i64);
    for _ in 0..TASK_EXIT_POLLS {
        let running = stack::stack_containers(&docker, &stack, None)
            .await
            .map_err(|error| error.to_string())?;
        if running.is_empty() {
            break;
        }
        tokio::time::sleep(TASK_EXIT_POLL).await;
    }
    Ok(Some(executor))
}

/// `stack rm` and the Docker configs and secrets the deploys created, waiting for the tasks and
/// network to go.
async fn remove_swarm_stack(docker: &DockerCli, service: &Service, executor: &ServerExecutor) -> Result<(), String> {
    let stack = super::swarm::stack_name(service.id as i64);
    stack::remove_previous(docker, &stack, &mut DeployLog::new(0, Vec::new())).await?;
    remove_stack_objects(docker, &stack, &[]).await?;
    let host = executor.command_executor().await?;
    OsCli::new(&host)
        .dir_api()
        .dir(crate::services::swarm::stacks::stack_file(&stack).trim_end_matches("/stack.yml"))
        .delete()
        .run()
        .await
        .map_err(|error| format!("removing the stack directory failed: {error}"))?;
    Ok(())
}

async fn remove_compose(docker: &DockerCli, service: &Service, remove_volumes: bool) -> Result<(), String> {
    let project = compose_plan(service, "")?.project;
    stack::remove_previous(docker, &project, &mut DeployLog::new(0, Vec::new())).await?;
    docker
        .compose()
        .down()
        .project(&project)
        .remove_orphans()
        .run()
        .await
        .map_err(|error| format!("docker compose down failed: {error}"))?;
    if !remove_volumes {
        return Ok(());
    }
    for label in ["com.docker.compose.project", "com.docker.stack.namespace"] {
        let volumes = docker
            .volumes()
            .list()
            .filter(VolumeFilter::label(label, &project))
            .list()
            .await
            .map_err(|error| format!("listing volumes failed: {error}"))?;
        for volume in volumes {
            docker
                .volumes()
                .rm(&volume.name)
                .run()
                .await
                .map_err(|error| format!("removing volume {} failed: {error}", volume.name))?;
        }
    }
    Ok(())
}

/// The images built for a service and the caches Heroku and Paketo builds leave per image.
async fn remove_build_artifacts(docker: &DockerCli, repository: &str) -> Result<(), String> {
    let images = docker
        .images()
        .list()
        .filter(ImageFilter::reference(repository))
        .list()
        .await
        .map_err(|error| format!("listing images failed: {error}"))?;
    for image in images {
        let tag = format!("{}:{}", image.repository, image.tag);
        docker
            .images()
            .rm(&tag)
            .run()
            .await
            .map_err(|error| format!("removing image {tag} failed: {error}"))?;
    }
    let caches = docker
        .volumes()
        .list()
        .filter(VolumeFilter::Name(format!("pack-cache-library_{repository}_")))
        .list()
        .await
        .map_err(|error| format!("listing build caches failed: {error}"))?;
    for cache in caches {
        docker
            .volumes()
            .rm(&cache.name)
            .run()
            .await
            .map_err(|error| format!("removing build cache {} failed: {error}", cache.name))?;
    }
    Ok(())
}

/// Returns a note about what was deliberately left on the host.
async fn remove_files(
    service: &Service,
    executor: &ServerExecutor,
    remove_volumes: bool,
) -> Result<Option<String>, String> {
    let id = service.id;
    let mut paths = vec![format!("/opt/openoxide/mounts/{id}")];
    let mut adjacent_env = None;
    let mut kept = None;
    match service.kind {
        ServiceKind::App => paths.push(format!("/opt/openoxide/apps/{id}")),
        ServiceKind::Compose => {
            let compose = compose_plan(service, "")?;
            let dir = compose.dir;
            if remove_volumes {
                paths.push(dir);
            } else {
                let written = [
                    "docker-compose.yml",
                    ".env",
                    "files",
                    "openoxide-build.yml",
                    "openoxide-placement.yml",
                ];
                paths.extend(written.map(|name| format!("{dir}/{name}")));
                // The checkout stays, as relative mounts keep their data in it; the variables do not.
                let repo = format!("{dir}/repo/");
                adjacent_env = compose
                    .file
                    .rsplit_once('/')
                    .filter(|_| compose.file.starts_with(&repo))
                    .map(|(parent, _)| format!("{parent}/.env"));
                kept = Some(dir);
            }
        }
        ServiceKind::Database => {
            if remove_volumes {
                let data = data_dir(id);
                paths.extend(data.strip_suffix("/data").map(str::to_string));
            }
        }
    }

    let host = executor.command_executor().await?;
    let cli = OsCli::new(&host);
    for path in &paths {
        cli.dir_api()
            .dir(path.as_str())
            .delete()
            .run()
            .await
            .map_err(|error| format!("removing {path} failed: {error}"))?;
    }
    if let Some(path) = adjacent_env {
        match cli.file_api().file(path.as_str()).delete().run().await {
            // A raw or never fetched project has no such file.
            Ok(_) | Err(ExecError::CommandFailed { .. }) => {}
            Err(error) => return Err(format!("removing {path} failed: {error}")),
        }
    }
    let Some(dir) = kept else { return Ok(None) };
    // Refuses a directory that still holds data the stack wrote, which is the point.
    let _ = cli.dir_api().dir(dir.as_str()).remove_if_empty().run().await;
    match cli.dir_api().dir(dir.as_str()).exists().run().await {
        Err(ExecError::CommandFailed { code: Some(1), .. }) => Ok(None),
        _ => Ok(Some(format!(
            "Kept {dir} (a Git checkout is in {dir}/repo): data the stack wrote there stays. Delete it by hand once you no longer need it."
        ))),
    }
}
