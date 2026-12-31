use crate::prelude::*;
use crate::services::deploy::common::write_stack_file;
use crate::services::deploy::postgres::create_statements_extension;
use crate::tasks::deploy::swarm::{Overlay, SwarmStack};
use os::docker::core::types::ResolveImage;
use os::docker::error::{DockerObject, is_already_exists, is_missing};
use os::docker::query::{ContainerFilter, ContainerStatus};
use os::docker::{DockerCli, NetworkDriver};
use std::collections::BTreeMap;

/// Whether an existing network is one Swarm services can share across nodes.
pub fn verify_overlay(name: &str, driver: &str, scope: &str) -> Result<(), String> {
    if driver == "overlay" && scope == "swarm" {
        return Ok(());
    }
    Err(format!(
        "A network named {name} already exists but is a {driver} network with {scope} scope, not a Swarm overlay. Remove or rename it, then try again."
    ))
}

/// Creates the overlays that are missing. A host that is no manager has none to create.
pub(crate) async fn create_missing(docker: &DockerCli, overlays: &[Overlay]) -> Result<(), String> {
    let info = docker.swarm().inspect().await.map_err(|e| e.to_string())?;
    if !info.control_available {
        return Ok(());
    }
    for Overlay { name, attachable } in overlays {
        let networks = docker.networks();
        match networks.inspect(name).await {
            Ok(existing) => {
                verify_overlay(name, &existing.driver, &existing.scope)?;
                continue;
            }
            Err(ExecError::CommandFailed { .. }) => {}
            Err(error) if is_missing(&error, DockerObject::Network, name) => {}
            Err(error) => return Err(error.to_string()),
        }
        let create = networks.create(name).driver(NetworkDriver::Overlay);
        let create = if *attachable {
            create.attachable()
        } else {
            create.opt("encrypted", "true")
        };
        match create.run().await {
            Ok(_) => {}
            // A concurrent setup created it between the inspect and the create.
            Err(error) if is_already_exists(&error) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// The image the tasks run: `repo:tag@sha256:...` as the manager resolved it.
pub fn running_image(inspect: &serde_json::Value) -> Option<String> {
    inspect
        .pointer("/Spec/TaskTemplate/ContainerSpec/Image")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

pub(crate) const SERVICE_ID_LABEL: &str = "openoxide.service_id";

pub(crate) async fn deploy(cli: &OsCli<'_>, stack: &SwarmStack) -> Result<(), String> {
    let docker = cli.docker();
    emit::step(format!("Writing the stack file {} on {}", stack.file, stack.manager));
    write_stack_file(cli, &stack.file, stack.yaml.expose()).await?;
    create_configs(&docker, stack).await?;
    create_secrets(&docker, stack).await?;

    emit::step(format!(
        "Running docker stack deploy {} on {}",
        stack.stack, stack.manager
    ));
    let mut deploy = docker
        .stacks()
        .deploy(&stack.stack)
        .compose_file(&stack.file)
        .prune()
        .with_registry_auth();
    if stack.local_image {
        deploy = deploy.resolve_image(ResolveImage::Never);
    }
    let out = deploy
        .run()
        .await
        .map_err(|e| format!("docker stack deploy failed: {e}"))?;
    for text in [&out.stdout, &out.stderr] {
        let text = text.trim_end();
        if !text.is_empty() {
            emit::log(text);
        }
    }
    Ok(())
}

pub(crate) async fn create_configs(docker: &DockerCli, stack: &SwarmStack) -> Result<(), String> {
    for (name, content) in &stack.configs {
        match docker
            .configs()
            .create(name)
            .label(SERVICE_ID_LABEL, &stack.service_id)
            .from_string(content.expose())
            .run()
            .await
        {
            Ok(_) => emit::step(format!("Created Docker config {name}")),
            // Names carry a hash of the content, so an existing one already holds these bytes.
            Err(error) if is_already_exists(&error) => {}
            Err(error) => return Err(format!("docker config create failed: {error}")),
        }
    }
    Ok(())
}

pub(crate) async fn create_secrets(docker: &DockerCli, stack: &SwarmStack) -> Result<(), String> {
    for secret in &stack.secrets {
        match docker
            .secrets()
            .create(&secret.docker_name)
            .label(SERVICE_ID_LABEL, &stack.service_id)
            .from_string(secret.value.expose())
            .run()
            .await
        {
            Ok(_) => emit::step(format!(
                "Created Docker secret {} for {}",
                secret.docker_name, secret.variable
            )),
            Err(error) if is_already_exists(&error) => {}
            Err(error) => return Err(format!("docker secret create for {} failed: {error}", secret.variable)),
        }
    }
    Ok(())
}

/// The configs and secrets a stack made and no longer names.
pub async fn remove_stack_objects(docker: &DockerCli, stack: &str, keep: &[String]) -> Result<(), String> {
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

pub(crate) const SWARM_SERVICE_LABEL: &str = "com.docker.swarm.service.name";

/// Creates `pg_stat_statements` for a Swarm service, whose task has to run on this Docker host.
/// The database is already serving, so every failure is only a warning.
pub(crate) async fn enable_statements(docker: &DockerCli, service: &str, env: &BTreeMap<String, String>) {
    let warn = |reason: &str| {
        emit::step(format!(
            "Warning: query statistics (pg_stat_statements) were not enabled: {reason}"
        ));
    };
    let tasks = docker
        .containers()
        .ps()
        .filter(ContainerFilter::Status(ContainerStatus::Running))
        .filter(ContainerFilter::label(SWARM_SERVICE_LABEL, service))
        .list()
        .await;
    match tasks.map(|tasks| tasks.into_iter().next()) {
        Ok(Some(task)) => {
            emit::step("Enabling query statistics");
            if let Err(error) = create_statements_extension(docker, &task.id, env).await {
                warn(&error);
            }
        }
        Ok(None) => warn("the database task runs on another Swarm node"),
        Err(error) => warn(&error.to_string()),
    }
}
