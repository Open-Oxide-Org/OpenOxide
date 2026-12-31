//! The Swarm sibling of `execute`. Cluster commands run on the control server, a reachable manager;
//! builds and files go to the target server, whose node runs the tasks. Nothing here runs for
//! standalone services.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::docker::core::types::NodeAvailability;
use os::exec::CommandExecutor;
use sha2::{Digest, Sha256};

use super::converge::update_timeout_ms;
use super::distribute::{self, Distribution};
use super::render::{Mount, RenderInput, RenderOverrides, SecretRef, render_with};
use super::rollout::{self, Previous};
use super::settings::{Constraint, ConstraintKey, Context, ModeKind, SwarmSettings, TargetNode};
use crate::jobs::deploy_log::DeployLog;
use crate::models::{Server, Service};
use crate::services::agent::types::{SWARM_INTERNAL_NETWORK, SWARM_NETWORK};
use crate::services::deploy::engine::with_postgres_data;
use crate::services::deploy::execute::{detect_runtime_in, docker_login, fetch_and_build, pull_image};
use crate::services::deploy::plan::{ContainerPlan, DeployPlan, Released, SwarmPlan, SwarmRecord, container_name};
use crate::services::deploy::registry::RegistryLogin;
use crate::services::deploy::rollout::Swap;
use crate::services::deploy::rollout_task;
use crate::services::deploy::source::RepositoryAuth;
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm::{self, NodeState, PlacementTarget, SwarmNode, SwarmStatus};
use host_tasks::head_commit;
use host_tasks::{
    DeployError, DeploySwarmService, EnableSwarmStatements, EnsureOverlays, Overlay, PrepareBinds, PrepareDirectories,
    PruneStackObjects, PushImage, ReleaseSwarmService, Secret, StackSecret, SwarmStack, SwarmWait, require_member,
    retry, running_image,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// One server and the links a deployment uses to work on it.
pub(crate) struct Host {
    pub server: Server,
    pub link: ServerExecutor,
    pub commands: CommandExecutor,
}

impl Host {
    pub(crate) async fn connect(server: Server) -> Result<Self, String> {
        let link = ServerExecutor::new(&server)?;
        let commands = link.command_executor().await?;
        Ok(Self { server, link, commands })
    }
}

/// Everything a Swarm deployment of one service works with.
pub(crate) struct SwarmDeploy<'a> {
    pub service: &'a Service,
    /// The server the user picked, which may be a worker.
    pub server: &'a Server,
    pub plan: &'a DeployPlan,
    pub control: &'a Host,
    pub target: &'a PlacementTarget,
    pub registry: Option<&'a RegistryLogin>,
    pub auth: Option<&'a RepositoryAuth>,
    pub swap: &'a Swap,
}

/// What the checks before a build settled.
struct Ready {
    /// Where images are built and files kept; `None` when that is the control server.
    target: Option<Host>,
    control_node: SwarmNode,
    /// The only node the tasks may run on, if there is one.
    pin: Option<TargetNode>,
    distribution: Distribution,
}

impl Ready {
    /// The settings to render with: data placed for the first time on an unpinned service is held
    /// to the control node by id, since another node may share its hostname.
    fn placed(&self, settings: &SwarmSettings, plan: &SwarmPlan) -> SwarmSettings {
        let mut placed = settings.clone();
        if self.pin.is_none()
            && placed.pinned_node.is_none()
            && !self.control_node.hostname.is_empty()
            && plan.mounts.iter().any(Mount::is_node_local)
            && !chosen_constraints(settings).any(|constraint| constraint.chooses_node())
        {
            placed.pinned_node = Some(self.control_node.hostname.clone());
            placed.pinned_node_id = Some(self.control_node.id.clone());
        }
        placed
    }

    fn overrides(&self, plan: &SwarmPlan) -> RenderOverrides {
        RenderOverrides {
            target_node: self.pin.clone(),
            ..plan.overrides()
        }
    }
}

/// Whether the panel has the server in a cluster.
pub(crate) fn in_cluster(server: &Server) -> bool {
    server.swarm_role.is_some() || server.swarm_cluster_id.is_some() || server.swarm_node_id.is_some()
}

/// [`require_member`] for a server the panel knows.
pub(crate) fn ensure_member(server: &Server, status: &SwarmStatus) -> Result<(), String> {
    require_member(&server.name, in_cluster(server), status.active, &status.state)
}

/// Why `server` itself no longer answers as a manager, when it left its cluster.
pub(crate) async fn dropped_out(server: &Server) -> Option<String> {
    let status = swarm::status(&swarm::docker(server).ok()?).await.ok()?;
    ensure_member(server, &status).err()
}

/// Whether the plan runs an image no registry has, so only the node that built it can start it.
fn runs_local_image(plan: &DeployPlan, container: &ContainerPlan) -> bool {
    match plan {
        DeployPlan::App { .. } => true,
        // Pushed images carry their registry's host or namespace; built ones only the service's name.
        DeployPlan::Release { .. } => container
            .image
            .strip_prefix(&container_name(container.service_id))
            .is_some_and(|rest| rest.starts_with(':')),
        _ => false,
    }
}

fn chosen_constraints(settings: &SwarmSettings) -> impl Iterator<Item = Constraint> {
    settings
        .placement
        .iter()
        .flat_map(|placement| &placement.constraints)
        .filter_map(|text| Constraint::parse(text))
}

/// Refuses a node that cannot take the service's tasks, which would otherwise stay pending.
fn check_node(name: &str, node: &SwarmNode, settings: &SwarmSettings, replicas: u64) -> Result<(), String> {
    match node.status {
        NodeState::Ready => {}
        NodeState::Down => {
            return Err(format!(
                "{name} is down in the cluster, so nothing was built. Bring it back online first."
            ));
        }
        NodeState::Disconnected | NodeState::Unknown => {
            return Err(format!(
                "{name} is not ready in the cluster, so nothing was built. Wait for it to reconnect."
            ));
        }
    }
    match node.availability {
        NodeAvailability::Active => {}
        NodeAvailability::Drain => {
            return Err(format!(
                "{name} is drained and takes no tasks, so nothing was built. Set it to Active first."
            ));
        }
        NodeAvailability::Pause => {
            return Err(format!(
                "{name} is paused and takes no new tasks, so nothing was built. Set it to Active first."
            ));
        }
    }
    for constraint in chosen_constraints(settings) {
        let actual = match &constraint.key {
            ConstraintKey::NodeRole => node.role.to_string(),
            ConstraintKey::Other(key) => match key.strip_prefix("node.labels.") {
                Some(label) => node.labels.get(label).cloned().unwrap_or_default(),
                None => continue,
            },
            _ => continue,
        };
        if constraint.contradicts(&constraint.key, &actual) {
            return Err(format!(
                "The placement constraint `{constraint}` rules out {name}, the node this service must run on. Remove the constraint or choose another server."
            ));
        }
    }
    let limit = settings.placement.as_ref().and_then(|placement| placement.max_replicas);
    if let (Some(limit), Some(wanted)) = (limit, settings.effective_replicas(replicas))
        && settings.mode_kind() == ModeKind::Replicated
        && wanted > limit
    {
        return Err(format!(
            "{wanted} replicas cannot run on {name} alone: the placement allows {limit} per node."
        ));
    }
    Ok(())
}

/// Connects to the target and confirms it still is the cluster node the panel recorded.
async fn reach_target(server: &Server, node_id: &str) -> Result<Host, String> {
    let unreachable = |error: String| format!("{} cannot be reached, so nothing was built: {error}", server.name);
    let host = Host::connect(server.clone()).await.map_err(unreachable)?;
    let status = swarm::status(&host.link.docker(PROBE_TIMEOUT))
        .await
        .map_err(unreachable)?;
    ensure_member(server, &status)?;
    if status.node_id.as_deref() != Some(node_id) {
        return Err(format!(
            "{} joined the cluster again under another node id. Sync its cluster, then redeploy.",
            server.name
        ));
    }
    Ok(host)
}

/// Refuses to start a service away from the data it already has.
async fn check_data(deploy: &SwarmDeploy<'_>, swarm_plan: &SwarmPlan, node: &SwarmNode) -> Result<(), String> {
    let SwarmDeploy {
        service,
        server,
        control,
        ..
    } = deploy;
    let saved = swarm_plan.settings.pinned_node.as_deref();
    let on_node =
        matches!(deploy.target, PlacementTarget::Node { .. }) && swarm_plan.settings.pins(&node.id, &node.hostname);
    // The cluster just said the data is on the target; the stored snapshot may be older than that.
    if !on_node
        && let Some(reason) = service
            .stranded_data(service.deploy_mode, Some(service.swarm_target_on(server)), server)
            .await
            .map_err(|error| error.to_string())?
    {
        return Err(reason);
    }
    let failed_over = server.swarm_manager() && control.server.id != server.id;
    if failed_over
        && matches!(deploy.target, PlacementTarget::Anywhere)
        && saved.is_none()
        && service.last_deployed_at.is_some()
        && swarm_plan.mounts.iter().any(Mount::is_node_local)
        && !chosen_constraints(&swarm_plan.settings).any(|constraint| constraint.chooses_node())
    {
        return Err(format!(
            "{} does not answer as a manager and this service's data may be on it. Bring it back online, then redeploy.",
            server.name
        ));
    }
    Ok(())
}

/// Every reason to refuse the deployment that can be known before anything is built or changed.
async fn preflight(deploy: &SwarmDeploy<'_>, log: &mut DeployLog) -> Result<Ready, String> {
    let (container, swarm_plan) = container_of(deploy.plan)?;
    let settings = &swarm_plan.settings;
    let control = &deploy.control.server;
    let docker = OsCli::new(&deploy.control.commands).docker();

    let status = swarm::status(&docker).await?;
    ensure_member(control, &status)?;
    if !status.manager {
        return Err(format!(
            "{} is not a Swarm manager, so it cannot deploy to the cluster.",
            control.name
        ));
    }
    let nodes = swarm::nodes(&docker, status.node_id.as_deref()).await?;
    let control_node = nodes
        .iter()
        .find(|node| node.current)
        .ok_or_else(|| format!("{} did not list itself among the cluster's nodes.", control.name))?;
    log.step(format!(
        "Control: {} (node {}, manager) runs the cluster commands",
        control.name, control_node.hostname
    ))
    .await;

    let (target_server, node) = match deploy.target {
        PlacementTarget::Anywhere => (control, control_node),
        PlacementTarget::Node { server, node_id } => {
            let node = nodes.iter().find(|node| node.id == *node_id).ok_or_else(|| {
                format!(
                    "{} is no longer in this cluster. Sync its cluster or join it again.",
                    server.name
                )
            })?;
            (server, node)
        }
    };
    let name = &target_server.name;
    let pinned = matches!(deploy.target, PlacementTarget::Node { .. });
    log.step(if pinned {
        format!(
            "Target: {name} (node {}, {}) holds the image and files and runs every task",
            node.hostname, node.role
        )
    } else {
        format!("Target: any node the cluster picks; the image and files are prepared on {name}")
    })
    .await;

    let local_image = runs_local_image(deploy.plan, container);
    let distribution = distribute::decide(
        settings,
        swarm_plan.replicas,
        local_image,
        swarm_plan.push_to.as_deref(),
        pinned,
    )?;
    let keeps_image = distribution == Distribution::PinToBuildNode;
    let pin = (pinned || keeps_image).then(|| TargetNode::new(&node.id).hostname(&node.hostname));

    check_data(deploy, swarm_plan, node).await?;
    let keeps_data = swarm_plan.is_database || swarm_plan.mounts.iter().any(Mount::is_node_local);
    if keeps_data
        && settings
            .data_node_id()
            .is_some_and(|id| nodes.iter().all(|listed| listed.id != id))
        && !chosen_constraints(settings).any(|constraint| constraint.chooses_node())
    {
        return Err(format!(
            "This service's data is on {}, which is no longer in this cluster under the same id. Sync the cluster or join it again.",
            settings.pinned_node.as_deref().unwrap_or_default()
        ));
    }
    if pin.is_some() {
        check_node(name, node, settings, swarm_plan.replicas)?;
    }
    if pinned && matches!(settings.mode_kind(), ModeKind::Global | ModeKind::GlobalJob) {
        log.step(format!(
            "Warning: global mode is limited to {name}, so it runs one task instead of one per node"
        ))
        .await;
    }

    let target = if target_server.id == control.id {
        None
    } else {
        Some(reach_target(target_server, &node.id).await?)
    };
    if local_image && matches!(deploy.plan, DeployPlan::Release { .. }) {
        let builds_on = target.as_ref().unwrap_or(deploy.control);
        OsCli::new(&builds_on.commands)
            .docker()
            .image(&container.image)
            .inspect()
            .await
            .map_err(|error| {
                format!(
                    "The image {} was never pushed to a registry and is not on {name}. Deploy again instead of rolling back: {error}",
                    container.image
                )
            })?;
    }

    let ready = Ready {
        target,
        control_node: control_node.clone(),
        pin,
        distribution,
    };
    // Rendered once with the unresolved image, so placement errors surface before a long build.
    let input = render_input(container, swarm_plan, &container.image, None, control_node);
    render_with(
        &input,
        &ready.placed(settings, swarm_plan),
        &ready.overrides(swarm_plan),
    )
    .map_err(errors)?;
    if keeps_image {
        log.step(format!(
            "No registry is set: the image stays on {name}, so the service runs only there"
        ))
        .await;
    }
    Ok(ready)
}

fn render_input<'a>(
    container: &ContainerPlan,
    swarm_plan: &SwarmPlan,
    image: &'a str,
    digest: Option<&'a str>,
    control_node: &'a SwarmNode,
) -> RenderInput<'a> {
    let has_local_mounts = swarm_plan.mounts.iter().any(Mount::is_node_local);
    let secrets = secrets_of(&swarm_plan.stack, &container.env)
        .into_iter()
        .map(|(secret, _)| secret)
        .collect();
    RenderInput {
        service_id: container.service_id as i64,
        image,
        image_digest: digest,
        replicas: swarm_plan.replicas,
        command: container.command.clone(),
        environment: container.env.clone(),
        secrets,
        mounts: swarm_plan.mounts.clone(),
        first_deploy_node: Some(control_node.hostname.as_str()).filter(|name| has_local_mounts && !name.is_empty()),
        context: Context {
            is_database: swarm_plan.is_database,
            reserved_ports: Vec::new(),
        },
    }
}

/// The variables the app asked to read from a file: `KEY_FILE=/run/secrets/KEY` next to `KEY`
/// delivers `KEY` as a Docker secret. Every other variable stays in the environment.
fn secrets_of<'a>(stack: &str, env: &'a BTreeMap<String, String>) -> Vec<(SecretRef, &'a str)> {
    env.iter()
        .filter(|(key, value)| {
            !value.is_empty()
                && env
                    .get(&format!("{key}_FILE"))
                    .is_some_and(|path| path.strip_prefix("/run/secrets/") == Some(key.as_str()))
        })
        .map(|(key, value)| {
            // Secrets cannot be changed in place, so a new value needs a new name.
            let hash = Sha256::digest(format!("{key}\0{value}").as_bytes());
            let short: String = hash.iter().take(6).map(|byte| format!("{byte:02x}")).collect();
            let secret = SecretRef {
                name: key.clone(),
                docker_name: format!("{stack}-env-{short}"),
            };
            (secret, value.as_str())
        })
        .collect()
}

/// `stack deploy` reads the credentials on the manager and hands them to every node, while a build
/// is pushed from the target, so both sign in.
async fn sign_in(
    registry: &RegistryLogin,
    hosts: [Option<&Host>; 2],
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    for host in hosts.into_iter().flatten() {
        let name = &host.server.name;
        log.step(format!("Signing in to registry {} on {name}", registry.host))
            .await;
        docker_login(registry, &host.link, &host.commands, swap, log)
            .await
            .map_err(|error| format!("{name}: {error}"))?;
    }
    Ok(())
}

async fn prepare_binds(host: &Host, plan: &SwarmPlan, swap: &Swap, log: &mut DeployLog) -> Result<(), String> {
    let sources: Vec<String> = plan
        .mounts
        .iter()
        .filter_map(|mount| match mount {
            Mount::Bind { source, .. } => Some(source.clone()),
            _ => None,
        })
        .collect();
    if sources.is_empty() {
        return Ok(());
    }
    let task = PrepareBinds {
        sources,
        server: host.server.name.clone(),
    };
    rollout_task::step(&host.link, &host.commands, task, swap, log).await
}

fn container_of(plan: &DeployPlan) -> Result<(&ContainerPlan, &SwarmPlan), String> {
    plan.container()
        .and_then(|container| container.swarm.as_ref().map(|swarm| (container, swarm)))
        .ok_or_else(|| "This deployment is not planned for Swarm.".to_string())
}

fn errors(errors: Vec<super::settings::SettingsError>) -> String {
    let lines: Vec<String> = errors.iter().map(ToString::to_string).collect();
    format!("The Swarm settings are not valid: {}", lines.join("; "))
}

/// The rendered stack with what it refers to, as the manager is told to deploy it.
fn swarm_stack(
    plan: &SwarmPlan,
    env: &BTreeMap<String, String>,
    yaml: String,
    local_image: bool,
    manager: &Server,
) -> SwarmStack {
    SwarmStack {
        stack: plan.stack.clone(),
        file: plan.stack_file.clone(),
        yaml: Secret::new(yaml),
        service_id: plan.stack.trim_start_matches("openoxide-svc-").to_string(),
        configs: plan
            .configs
            .iter()
            .map(|(name, content)| (name.clone(), Secret::new(content)))
            .collect(),
        secrets: secrets_of(&plan.stack, env)
            .into_iter()
            .map(|(secret, value)| StackSecret {
                docker_name: secret.docker_name,
                variable: secret.name,
                value: Secret::new(value),
            })
            .collect(),
        local_image,
        manager: manager.name.clone(),
    }
}

/// The configs and secrets the release names.
fn kept_objects(swarm: &SwarmPlan, env: &BTreeMap<String, String>) -> Vec<String> {
    swarm
        .configs
        .iter()
        .map(|(name, _)| name.clone())
        .chain(
            secrets_of(&swarm.stack, env)
                .into_iter()
                .map(|(secret, _)| secret.docker_name),
        )
        .collect()
}

/// Only once the new tasks run, as the old ones use the previous files and secrets until then.
async fn remove_stale_objects(
    host: &Host,
    swarm: &SwarmPlan,
    env: &BTreeMap<String, String>,
    swap: &Swap,
    log: &mut DeployLog,
) {
    let keep = kept_objects(swarm, env);
    let task = PruneStackObjects {
        stack: swarm.stack.clone(),
        keep,
    };
    if let Err(error) = rollout_task::step(&host.link, &host.commands, task, swap, log).await {
        log.step(format!("Warning: old configs or secrets were left behind: {error}"))
            .await;
    }
}

fn digest_of(image: &str) -> Option<String> {
    image.split_once('@').map(|(_, digest)| digest.to_owned())
}

/// The environment with its values hidden, for the snapshot kept with the deployment.
fn redacted(input: &RenderInput, settings: &SwarmSettings, overrides: &RenderOverrides) -> Option<String> {
    let mut hidden = input.clone();
    hidden.environment = input
        .environment
        .keys()
        .map(|key| (key.clone(), "<redacted>".to_owned()))
        .collect::<BTreeMap<_, _>>();
    render_with(&hidden, settings, overrides)
        .ok()
        .map(|rendered| rendered.yaml)
}

/// What the cluster runs once a release has converged.
struct Live {
    previous_version: u64,
    state: String,
    /// The image the tasks run.
    image: Option<String>,
}

/// Everything releasing a rendered stack on the manager works with.
struct Release<'a> {
    control: &'a Host,
    /// Where the database's task may run, when query statistics are to be enabled.
    statistics_host: Option<&'a Host>,
    swarm: &'a SwarmPlan,
    env: &'a BTreeMap<String, String>,
    settings: &'a SwarmSettings,
    swap: &'a Swap,
}

impl Release<'_> {
    fn keep(&self) -> Vec<String> {
        kept_objects(self.swarm, self.env)
    }

    fn statistics_env(&self) -> BTreeMap<String, Secret> {
        self.env
            .iter()
            .map(|(key, value)| (key.clone(), Secret::new(value)))
            .collect()
    }

    /// The whole release in one call to the manager. `None` when its host cannot take it, with
    /// nothing started.
    async fn in_one_task(&self, stack: &SwarmStack, log: &mut DeployLog) -> Result<Option<Live>, String> {
        let Release {
            control,
            statistics_host,
            swarm,
            settings,
            swap,
            ..
        } = *self;
        let kind = settings.mode_kind();
        let here = statistics_host.filter(|host| host.server.id == control.server.id);
        let task = ReleaseSwarmService {
            stack: stack.clone(),
            service: swarm.service.clone(),
            wait: SwarmWait {
                timeout_ms: update_timeout_ms(
                    settings.update_config.as_ref(),
                    settings.rollback_config.as_ref(),
                    swarm.replicas,
                ),
                replicas: swarm.replicas,
                job: kind.is_job(),
                completions: (kind == ModeKind::ReplicatedJob).then(|| settings.job_completions()),
            },
            keep: self.keep(),
            statistics: here.map(|_| self.statistics_env()),
        };
        let report = rollout_task::on_linked_host(&control.link, task, swap, log).await;
        let Some(report) = report? else {
            return Ok(None);
        };
        swap.mark(0);
        if here.is_none() {
            self.enable_statements(log).await?;
        }
        Ok(Some(Live {
            previous_version: report.previous_version,
            state: report.state,
            image: report.image,
        }))
    }

    /// The same release, a step at a time.
    async fn by_steps(&self, stack: SwarmStack, log: &mut DeployLog) -> Result<Live, String> {
        let mut docker = OsCli::new(&self.control.commands).docker();
        let before = rollout::previous(&docker, &self.swarm.service).await?;
        self.swap.mark(if before.is_new() {
            Swap::SWARM_FIRST
        } else {
            Swap::SWARM_UPDATING
        });
        rollout_task::step(
            &self.control.link,
            &self.control.commands,
            DeploySwarmService { stack },
            self.swap,
            log,
        )
        .await?;
        self.settle(&mut docker, before, log).await
    }

    /// A release task that failed because its manager is gone says nothing about the rollout, which
    /// the cluster carries on with: another manager is asked how it went. Nothing is deployed again.
    async fn watch_elsewhere(&self, error: String, log: &mut DeployLog) -> Result<Live, String> {
        // `None` when the task never reached the deploy, so there is nothing to watch.
        let before = self.swap.swarm_before();
        let elsewhere = match before {
            Some(_) => swarm::control(&self.control.server)
                .await
                .ok()
                .filter(|(next, _)| next.id != self.control.server.id),
            None => None,
        };
        if let Err(stop) = self.swap.stop_host_task().await {
            log.step(format!("Could not stop the task on the host: {stop}")).await;
        }
        let (Some(before), Some((next, mut docker))) = (before, elsewhere) else {
            return Err(error);
        };
        log.step(format!("{error}\nWatching the rollout through {}", next.name))
            .await;
        self.settle(&mut docker, before, log).await
    }

    /// Waits for the deployed stack, then clears what the old one used and reads what runs.
    async fn settle(&self, docker: &mut DockerCli, before: Previous, log: &mut DeployLog) -> Result<Live, String> {
        let Release {
            control,
            swarm,
            env,
            settings,
            swap,
            ..
        } = *self;
        let converged = rollout::wait(
            &control.server,
            docker,
            &swarm.service,
            settings,
            swarm.replicas,
            before,
            log,
        )
        .await?;
        swap.mark(0);
        remove_stale_objects(control, swarm, env, swap, log).await;
        log.step(format!(
            "Swarm service {} converged ({})",
            swarm.service, converged.state
        ))
        .await;
        if let Ok(tasks) = rollout::tasks(docker, &swarm.service).await {
            let nodes: BTreeSet<String> = tasks
                .into_iter()
                .filter(|task| task.desired_state.eq_ignore_ascii_case("running") && !task.node.is_empty())
                .map(|task| task.node)
                .collect();
            if !nodes.is_empty() {
                log.step(format!(
                    "Running on {}",
                    nodes.into_iter().collect::<Vec<_>>().join(", ")
                ))
                .await;
            }
        }
        self.enable_statements(log).await?;
        let inspect = retry::transient(|| async { docker.services().inspect_raw(&swarm.service).await })
            .await
            .map_err(DeployError::ServiceInspect)?;
        Ok(Live {
            previous_version: before.version,
            state: converged.state,
            image: running_image(&inspect),
        })
    }

    async fn enable_statements(&self, log: &mut DeployLog) -> Result<(), String> {
        let Some(host) = self.statistics_host else {
            return Ok(());
        };
        let task = EnableSwarmStatements {
            service: self.swarm.service.clone(),
            env: self.statistics_env(),
        };
        rollout_task::step(&host.link, &host.commands, task, self.swap, log).await
    }
}

/// Deploys the plan as a stack of one Swarm service and returns what was released.
pub(crate) async fn deploy(deploy: &SwarmDeploy<'_>, log: &mut DeployLog) -> Result<Released, String> {
    let (plan, swap) = (deploy.plan, deploy.swap);
    let (container, swarm_plan) = container_of(plan)?;
    let settings = &swarm_plan.settings;
    let ready = preflight(deploy, log).await?;

    let control = deploy.control;
    let target = ready.target.as_ref().unwrap_or(control);
    let target_name = &target.server.name;
    let target_cli = OsCli::new(&target.commands);
    let target_docker = target_cli.docker();

    if let Some(registry) = deploy.registry {
        sign_in(registry, [ready.target.as_ref(), Some(control)], swap, log).await?;
    }
    let overlays = EnsureOverlays {
        overlays: vec![
            Overlay {
                name: SWARM_NETWORK.to_string(),
                attachable: true,
            },
            Overlay {
                name: SWARM_INTERNAL_NETWORK.to_string(),
                attachable: false,
            },
        ],
    };
    rollout_task::step(&control.link, &control.commands, overlays, swap, log).await?;

    let mut image = container.image.clone();
    let mut digest = None;
    // Unpinned tasks follow a saved data pin, whose node had its files prepared when it was pinned.
    let data_is_here = ready.pin.is_some()
        || settings.pinned_node.is_none()
        || settings.pins(&ready.control_node.id, &ready.control_node.hostname);
    match plan {
        DeployPlan::App { .. } => {
            log.step(format!("Building on {target_name}")).await;
            fetch_and_build(plan, &target.link, &target.commands, deploy.auth, swap, log).await?;
        }
        DeployPlan::Image { .. } => {
            // Pulled here too so a bad reference shows in the log before the stack is touched.
            pull_image(&target.link, &target.commands, &image, swap, log).await?;
        }
        DeployPlan::Database { data_dir, .. } if data_is_here => {
            log.step(format!("Preparing data directory {data_dir} on {target_name}"))
                .await;
            let task = PrepareDirectories {
                dirs: vec![data_dir.clone()],
            };
            rollout_task::step(&target.link, &target.commands, task, swap, log).await?;
        }
        _ => {}
    }
    let located;
    let (container, swarm_plan) = if let DeployPlan::Database { postgres: true, .. } = plan {
        // Pulled to read where this image keeps its data; every node gets the same image.
        pull_image(&target.link, &target.commands, &image, swap, log).await?;
        located = with_postgres_data(&target_docker, container).await?;
        (&located, located.swarm.as_ref().unwrap_or(swarm_plan))
    } else {
        (container, swarm_plan)
    };
    if data_is_here {
        prepare_binds(target, swarm_plan, swap, log).await?;
    }
    if let Distribution::Push { target } = &ready.distribution {
        let task = PushImage {
            local: image.clone(),
            target: target.clone(),
        };
        let host = ready.target.as_ref().unwrap_or(control);
        digest = Some(rollout_task::step(&host.link, &host.commands, task, swap, log).await?);
        image.clone_from(target);
    }

    let has_local_mounts = swarm_plan.mounts.iter().any(Mount::is_node_local);
    // Explicit constraints choose the node themselves, so the control node may not hold the data.
    let placed_by_user = chosen_constraints(settings).any(|constraint| constraint.chooses_node());
    let data_node = match &ready.pin {
        Some(pin) => pin
            .hostname
            .clone()
            .map(|hostname| (hostname, pin.id.clone(), target.server.id)),
        None if placed_by_user => None,
        // A saved pin the control node does not answer to says nothing new about where the data is.
        None if !data_is_here => None,
        None => Some((
            ready.control_node.hostname.clone(),
            ready.control_node.id.clone(),
            control.server.id,
        )),
    }
    .filter(|(hostname, ..)| has_local_mounts && !hostname.is_empty());
    let placed = ready.placed(settings, swarm_plan);
    let overrides = ready.overrides(swarm_plan);
    let input = render_input(container, swarm_plan, &image, digest.as_deref(), &ready.control_node);
    let rendered = render_with(&input, &placed, &overrides).map_err(errors)?;
    for warning in &rendered.warnings {
        log.step(format!("Warning: {warning}")).await;
    }

    let stack = swarm_stack(
        swarm_plan,
        &container.env,
        rendered.yaml,
        // No registry knows this image.
        ready.distribution == Distribution::PinToBuildNode,
        &control.server,
    );
    let release = Release {
        control,
        statistics_host: matches!(plan, DeployPlan::Database { postgres: true, .. })
            .then(|| ready.target.as_ref().unwrap_or(control)),
        swarm: swarm_plan,
        env: &container.env,
        settings,
        swap,
    };
    let live = match release.in_one_task(&stack, log).await {
        Ok(Some(live)) => live,
        Ok(None) => release.by_steps(stack, log).await?,
        Err(error) => release.watch_elsewhere(error, log).await?,
    };
    let running = live.image;
    let image_digest = digest.clone().or_else(|| running.as_deref().and_then(digest_of));

    let mut released = Released {
        image_ref: Some(running.clone().unwrap_or_else(|| image.clone())),
        compose_snapshot: redacted(&input, &placed, &overrides),
        swarm: Some(SwarmRecord {
            service_version: live.previous_version,
            update_state: live.state,
            image_digest,
            pinned_node: data_node.as_ref().map(|(hostname, ..)| hostname.clone()),
            pinned_node_id: data_node.as_ref().map(|(_, id, _)| id.clone()),
            pinned_server_id: data_node.map(|(.., server)| server),
        }),
        ..Released::default()
    };
    if let DeployPlan::App { dir, source_dir, .. } = plan {
        released.commit_sha = head_commit(&target_cli, dir).await;
        released.runtime = detect_runtime_in(&target.link, &target_cli, source_dir).await;
    }
    Ok(released)
}
