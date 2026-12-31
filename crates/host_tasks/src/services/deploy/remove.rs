//! Taking a deleted service off the machine.

use std::time::Duration;

use os::docker::DockerCli;
use os::docker::query::filter::{ContainerFilter, ImageFilter, VolumeFilter};

use crate::prelude::*;
use crate::services::deploy::compose::{has_stack, remove_stack};
use crate::services::deploy::swarm::remove_stack_objects;
use crate::tasks::deploy::remove::{RemoveServiceReport, ServiceRemoval, Workload};

const TASK_EXIT_POLLS: u32 = 15;
const TASK_EXIT_POLL: Duration = Duration::from_secs(1);

pub(crate) async fn remove_service(removal: ServiceRemoval) -> Result<RemoveServiceReport, String> {
    let os = ctx::os();
    let cli = os.cli();
    let docker = cli.docker();
    let mut report = RemoveServiceReport::default();

    if let Some(stack) = &removal.wait_for_stack {
        wait_for_tasks(&docker, stack).await?;
    }
    if let Some(workload) = &removal.workload {
        remove_workload(&cli, workload).await?;
    }
    if let Some(repository) = &removal.images {
        emit::step(format!("Removing the images of {repository}"));
        if let Err(error) = remove_images(&docker, repository).await {
            report.warnings.push(error);
        }
    }
    match remove_files(&cli, &removal).await {
        Ok(kept) => report.kept = kept,
        Err(error) => report.warnings.push(error),
    }
    if let Some(stack) = &removal.stack_volumes
        && let Err(error) = remove_volumes(&docker, "com.docker.stack.namespace", stack).await
    {
        report
            .warnings
            .push(format!("volumes of {stack} were left behind: {error}"));
    }
    Ok(report)
}

async fn wait_for_tasks(docker: &DockerCli, stack: &str) -> Result<(), String> {
    for _ in 0..TASK_EXIT_POLLS {
        let out = docker
            .containers()
            .ps()
            .filter(ContainerFilter::Label(
                "com.docker.stack.namespace".into(),
                stack.to_string(),
            ))
            .format("{{.Names}}")
            .run()
            .await
            .map_err(|error| error.to_string())?;
        if out.stdout.trim().is_empty() {
            break;
        }
        tokio::time::sleep(TASK_EXIT_POLL).await;
    }
    Ok(())
}

async fn remove_workload(cli: &OsCli<'_>, workload: &Workload) -> Result<(), String> {
    let docker = cli.docker();
    match workload {
        Workload::Containers { names, volumes } => {
            for name in names {
                emit::step(format!("Removing the container {name}"));
                let mut remove = docker.container(name).remove().force();
                if *volumes {
                    remove = remove.volumes();
                }
                remove
                    .run()
                    .await
                    .map_err(|error| format!("removing {name} failed: {error}"))?;
            }
        }
        Workload::Compose { project, volumes } => {
            remove_present_stack(&docker, project).await?;
            emit::step(format!("Stopping the compose project {project}"));
            docker
                .compose()
                .down()
                .project(project)
                .remove_orphans()
                .run()
                .await
                .map_err(|error| format!("docker compose down failed: {error}"))?;
            if *volumes {
                for label in ["com.docker.compose.project", "com.docker.stack.namespace"] {
                    remove_volumes(&docker, label, project).await?;
                }
            }
        }
        Workload::SwarmStack { stack, dir } => {
            remove_present_stack(&docker, stack).await?;
            remove_stack_objects(&docker, stack, &[]).await?;
            cli.dir_api()
                .dir(dir.as_str())
                .delete()
                .run()
                .await
                .map_err(|error| format!("removing the stack directory failed: {error}"))?;
        }
    }
    Ok(())
}

async fn remove_present_stack(docker: &DockerCli, stack: &str) -> Result<(), String> {
    if has_stack(docker, stack).await? {
        emit::step(format!("Removing the Swarm stack {stack}"));
        remove_stack(docker, stack).await?;
    }
    Ok(())
}

async fn remove_volumes(docker: &DockerCli, label: &str, value: &str) -> Result<(), String> {
    let volumes = docker
        .volumes()
        .list()
        .filter(VolumeFilter::label(label, value))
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

/// The images built for a service and the caches Heroku and Paketo builds leave per image.
async fn remove_images(docker: &DockerCli, repository: &str) -> Result<(), String> {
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

/// The kept directory, when something is still in it.
async fn remove_files(cli: &OsCli<'_>, removal: &ServiceRemoval) -> Result<Option<String>, String> {
    for path in &removal.dirs {
        emit::step(format!("Removing {path}"));
        cli.dir_api()
            .dir(path.as_str())
            .delete()
            .run()
            .await
            .map_err(|error| format!("removing {path} failed: {error}"))?;
    }
    if let Some(path) = &removal.optional_file {
        match cli.file_api().file(path.as_str()).delete().run().await {
            // A raw or never fetched project has no such file.
            Ok(_) | Err(ExecError::CommandFailed { .. }) => {}
            Err(error) => return Err(format!("removing {path} failed: {error}")),
        }
    }
    let Some(dir) = &removal.keep_dir else {
        return Ok(None);
    };
    // Refuses a directory that still holds data the stack wrote, which is the point.
    let _ = cli.dir_api().dir(dir.as_str()).remove_if_empty().run().await;
    match cli.dir_api().dir(dir.as_str()).exists().run().await {
        Err(ExecError::CommandFailed { code: Some(1), .. }) => Ok(None),
        _ => Ok(Some(dir.clone())),
    }
}
