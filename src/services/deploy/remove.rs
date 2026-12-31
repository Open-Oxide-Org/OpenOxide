//! Takes a deleted service off its host. Data (database files, volumes, files a stack wrote beside
//! its compose file) stays unless the caller asks for it to go.

use host_tasks::{RemoveService, RemoveServiceReport, ServiceRemoval, Workload, remove_stack_objects};
use std::collections::HashSet;
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::docker::query::filter::{ImageFilter, VolumeFilter};
use os::exec::ExecError;

use super::plan::{compose_plan, container_name, data_dir};
use super::stack;
use super::stop_orphaned_task;
use crate::models::{Server, Service, ServiceKind, SwarmTarget};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::tasks;
use crate::services::swarm;

const TIMEOUT: Duration = Duration::from_secs(180);
const TASK_EXIT_POLLS: u32 = 15;
const TASK_EXIT_POLL: Duration = Duration::from_secs(1);

/// Fails only while something may still be running; leftover files are reported as warnings.
/// A linked host takes its whole part as one task.
pub async fn remove_from_host(
    service: &Service,
    executor: &ServerExecutor,
    remove_volumes: bool,
) -> Result<Vec<String>, String> {
    // It would put a container back once this had removed it.
    stop_orphaned_task(executor, service.id).await?;
    let mut warnings = Vec::new();
    // Volumes a stack labelled stay behind its removal, on every node that ran it.
    let cluster_stack = (remove_volumes && service.runs_on_cluster() && service.kind != ServiceKind::Compose)
        .then(|| super::swarm::stack_name(service.id as i64));

    let control_done = match takes_removal(executor).await {
        true => {
            let removal = ServiceRemoval {
                workload: Some(workload(service, remove_volumes)?),
                stack_volumes: cluster_stack.clone(),
                ..node_removal(service, remove_volumes)?
            };
            on_node(executor, removal).await?
        }
        false => None,
    };
    if control_done.is_none() {
        remove_workload(service, executor, remove_volumes).await?;
    }
    let mut hosts = vec![(executor.clone(), control_done)];

    match target_worker(service).await {
        Ok(Some(worker)) => {
            let done = match takes_removal(&worker).await {
                true => {
                    let removal = node_removal(service, remove_volumes).map(|removal| ServiceRemoval {
                        wait_for_stack: Some(super::swarm::stack_name(service.id as i64)),
                        stack_volumes: cluster_stack.clone(),
                        ..removal
                    });
                    match removal {
                        Ok(removal) => on_node(&worker, removal).await,
                        Err(error) => Err(error),
                    }
                }
                false => Ok(None),
            };
            let done = match done {
                Ok(None) => wait_for_tasks(service, &worker).await.map(|()| None),
                done => done,
            };
            match done {
                Ok(done) => hosts.push((worker, done)),
                Err(error) => warnings.push(format!("files on the service's worker were left behind: {error}")),
            }
        }
        Ok(None) => {}
        Err(error) => warnings.push(format!("files on the service's worker were left behind: {error}")),
    }

    for (host, done) in &hosts {
        if let Some(report) = done {
            warnings.extend(report.warnings.iter().cloned());
            warnings.extend(report.kept.as_deref().map(kept_note));
            continue;
        }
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
    let executor = ServerExecutor::new(&control)?;
    stop_orphaned_task(&executor, service.id).await?;
    if takes_removal(&executor).await {
        let removal = ServiceRemoval {
            workload: Some(workload(service, false)?),
            ..ServiceRemoval::default()
        };
        if on_node(&executor, removal).await?.is_some() {
            return Ok(());
        }
    }
    remove_workload(service, &executor, false).await
}

async fn takes_removal(executor: &ServerExecutor) -> bool {
    tasks::takes_tasks(executor).await
}

/// `None` when the host's agent does not know the task, so it has removed nothing.
async fn on_node(executor: &ServerExecutor, removal: ServiceRemoval) -> Result<Option<RemoveServiceReport>, String> {
    let task = RemoveService { removal };
    let done = tasks::on_link(executor, &task.into(), laravel::str::random(32), &mut |_| {}).await?;
    done.map(|report| serde_json::from_value(report).map_err(|error| format!("Unreadable task report: {error}")))
        .transpose()
}

/// What may be running for the service, as [`remove_workload`] removes it.
fn workload(service: &Service, remove_volumes: bool) -> Result<Workload, String> {
    if service.on_swarm() && service.kind != ServiceKind::Compose {
        let stack = super::swarm::stack_name(service.id as i64);
        let dir = stack_dir(&stack);
        return Ok(Workload::SwarmStack { stack, dir });
    }
    if service.kind == ServiceKind::Compose {
        return Ok(Workload::Compose {
            project: compose_plan(service, "")?.project,
            volumes: remove_volumes,
        });
    }
    Ok(Workload::Containers {
        names: container_names(service),
        volumes: remove_volumes,
    })
}

/// The images and files of the service on any machine that has them.
fn node_removal(service: &Service, remove_volumes: bool) -> Result<ServiceRemoval, String> {
    let paths = service_paths(service, remove_volumes)?;
    Ok(ServiceRemoval {
        images: (service.kind == ServiceKind::App).then(|| container_name(service.id)),
        dirs: paths.dirs,
        optional_file: paths.adjacent_env,
        keep_dir: paths.kept,
        ..ServiceRemoval::default()
    })
}

fn container_names(service: &Service) -> Vec<String> {
    let name = container_name(service.id);
    let leftovers = ["previous", "retired", "candidate"].map(|suffix| format!("{name}-{suffix}"));
    leftovers.into_iter().chain([name]).collect()
}

fn stack_dir(stack: &str) -> String {
    swarm::stacks::stack_file(stack)
        .trim_end_matches("/stack.yml")
        .to_string()
}

fn kept_note(dir: &str) -> String {
    format!(
        "Kept {dir} (a Git checkout is in {dir}/repo): data the stack wrote there stays. Delete it by hand once you no longer need it."
    )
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
    for container in container_names(service) {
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
async fn clear_cluster_nodes(
    service: &Service,
    control: &ServerExecutor,
    done: &[(ServerExecutor, Option<RemoveServiceReport>)],
) -> Vec<String> {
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
        // A host that took the removal as a task has done this.
        for (host, _) in done.iter().filter(|(_, task)| task.is_none()) {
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
    done: &[(ServerExecutor, Option<RemoveServiceReport>)],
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
            if takes_removal(&executor).await {
                let data = match service.kind {
                    ServiceKind::Database => node_removal(service, true)?,
                    _ => ServiceRemoval::default(),
                };
                let removal = ServiceRemoval {
                    stack_volumes: Some(project.to_string()),
                    ..data
                };
                if let Some(report) = on_node(&executor, removal).await? {
                    return match report.warnings.is_empty() {
                        true => Ok(()),
                        false => Err(report.warnings.join("; ")),
                    };
                }
            }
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

/// The worker a Swarm service is pinned to, which holds its builds and data while its stack is
/// removed from a manager.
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
    ServerExecutor::new(&server).map(Some)
}

/// A removed stack's tasks still use the files until they are gone.
async fn wait_for_tasks(service: &Service, executor: &ServerExecutor) -> Result<(), String> {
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
    Ok(())
}

/// `stack rm` and the Docker configs and secrets the deploys created, waiting for the tasks and
/// network to go.
async fn remove_swarm_stack(docker: &DockerCli, service: &Service, executor: &ServerExecutor) -> Result<(), String> {
    let stack = super::swarm::stack_name(service.id as i64);
    stack::remove_previous(docker, &stack).await?;
    remove_stack_objects(docker, &stack, &[]).await?;
    let host = executor.command_executor().await?;
    OsCli::new(&host)
        .dir_api()
        .dir(stack_dir(&stack))
        .delete()
        .run()
        .await
        .map_err(|error| format!("removing the stack directory failed: {error}"))?;
    Ok(())
}

async fn remove_compose(docker: &DockerCli, service: &Service, remove_volumes: bool) -> Result<(), String> {
    let project = compose_plan(service, "")?.project;
    stack::remove_previous(docker, &project).await?;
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

struct ServicePaths {
    dirs: Vec<String>,
    /// A file that may not exist.
    adjacent_env: Option<String>,
    /// Removed only when nothing is left in it.
    kept: Option<String>,
}

fn service_paths(service: &Service, remove_volumes: bool) -> Result<ServicePaths, String> {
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

    Ok(ServicePaths {
        dirs: paths,
        adjacent_env,
        kept,
    })
}

/// Returns a note about what was deliberately left on the host.
async fn remove_files(
    service: &Service,
    executor: &ServerExecutor,
    remove_volumes: bool,
) -> Result<Option<String>, String> {
    let ServicePaths {
        dirs,
        adjacent_env,
        kept,
    } = service_paths(service, remove_volumes)?;
    let host = executor.command_executor().await?;
    let cli = OsCli::new(&host);
    for path in &dirs {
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
        _ => Ok(Some(kept_note(&dir))),
    }
}
