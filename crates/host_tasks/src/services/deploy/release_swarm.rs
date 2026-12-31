//! Releasing a stack on a Swarm manager: deploy, wait, prune and report.

use std::collections::{BTreeMap, BTreeSet};

use os::docker::DockerCli;
use tokio::time::Instant;

use crate::prelude::*;
use crate::runtime::error::DeployError;
use crate::services::deploy::converge::{
    Converged, Watch, swarm_inspect, swarm_previous, swarm_task_rows, wanted_tasks,
};
use crate::services::deploy::rollout::RolloutStage;
use crate::services::deploy::swarm::{deploy, enable_statements, remove_stack_objects, running_image};
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::release_swarm::{SwarmReleaseReport, SwarmWait};
use crate::tasks::deploy::swarm::SwarmStack;
use crate::{emit, retry};

pub(crate) async fn release_swarm(
    stack: SwarmStack,
    service: String,
    wait: SwarmWait,
    keep: Vec<String>,
    statistics: Option<BTreeMap<String, Secret>>,
) -> Result<SwarmReleaseReport, String> {
    let os = ctx::os();
    let cli = os.cli();
    let docker = cli.docker();
    let before = swarm_previous(&docker, &service).await?;
    emit::rollout(match before.is_new() {
        true => RolloutStage::SwarmFirst,
        false => RolloutStage::SwarmUpdating {
            version: before.version,
            force_update: before.force_update,
        },
    })
    .await;
    emit::progress(0, 3);
    deploy(&cli, &stack).await?;
    emit::progress(1, 3);

    let watch = Watch::new(
        &service,
        wait.replicas,
        wait.job,
        wait.completions,
        wait.timeout_ms,
        before,
    );
    let converged = converge(&docker, &service, watch).await?;
    emit::rollout(RolloutStage::Idle).await;
    emit::progress(2, 3);

    if let Err(error) = remove_stack_objects(&docker, &stack.stack, &keep).await {
        emit::step(format!("Warning: old configs or secrets were left behind: {error}"));
    }
    emit::step(format!("Swarm service {service} converged ({})", converged.state));
    if let Ok(rows) = swarm_task_rows(&docker, &service).await {
        let nodes: BTreeSet<&str> = wanted_tasks(&rows)
            .into_iter()
            .filter(|task| !task.node.is_empty())
            .map(|task| task.node.as_str())
            .collect();
        if !nodes.is_empty() {
            emit::step(format!(
                "Running on {}",
                nodes.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    if let Some(env) = statistics {
        let env = env
            .iter()
            .map(|(key, value)| (key.clone(), value.expose().to_string()))
            .collect();
        enable_statements(&docker, &service, &env).await;
    }
    let inspect = retry::transient(|| async { docker.services().inspect_raw(&service).await })
        .await
        .map_err(DeployError::ServiceInspect)?;
    emit::progress(3, 3);

    Ok(SwarmReleaseReport {
        previous_version: before.version,
        state: converged.state,
        image: running_image(&inspect),
    })
}

/// A daemon that stops answering is asked again until the rollout's own time is up.
async fn converge(docker: &DockerCli, service: &str, mut watch: Watch) -> Result<Converged, String> {
    let started = Instant::now();
    let mut lost = false;
    loop {
        match swarm_inspect(docker, service).await {
            Ok(inspect) => {
                lost = false;
                let poll = watch.poll(docker, &inspect, started.elapsed()).await;
                if let Some(line) = poll.log {
                    emit::step(line);
                }
                if let Some(converged) = poll.outcome? {
                    return Ok(converged);
                }
            }
            Err(error) if os::docker::error::manager_unreachable(&error) => {
                if watch.expired(started.elapsed()) {
                    return Err(format!(
                        "Lost the connection to the Swarm managers while waiting for {service}, so its result is unknown. The cluster carries on with the rollout: {error}"
                    ));
                }
                if !lost {
                    emit::step(format!("The Swarm manager stopped answering: {error}"));
                    lost = true;
                }
            }
            Err(error) => return Err(format!("docker service inspect failed: {error}")),
        }
        tokio::time::sleep(Watch::interval()).await;
    }
}
