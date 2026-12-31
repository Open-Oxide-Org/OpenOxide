use std::time::Duration;

use laravel::db;
use laravel::model::update;
use laravel::queue::{Queueable, job};
use os::OsCli;
use tokio::time::Instant;

use crate::actions::deployments::{lock_in, start_pending};
use crate::actions::recovery;
use crate::config::timeouts::Timeouts;
use crate::events::{DeploymentFinished, ServiceDown};
use crate::jobs::deploy_log::{self, DeployLog};
use crate::models::{
    Deployment, DeploymentStatus, Environment, Project, Registry, Server, Service, ServiceKind, ServiceMount,
    ServicePatch, ServicePort, ServiceStatus,
};
use crate::services::deploy::swarm::distribute::attach_registry;
use crate::services::deploy::swarm::execute::{Host, SwarmDeploy, dropped_out};
use crate::services::deploy::{
    Access, ApplicationDeploy, PatchPath, PatchSet, PlannedPatch, RepositoryAuth, Swap, abandon_compose,
    abandon_rollout, abandon_swarm, apply_options, deploy_application, deploy_compose, execute, execute_swarm,
    generate_password, is_serving, needs_password, registry_sign_in, released, resolve_auth, secret_values,
    signs_in_on_rollout, stop_orphaned_task,
};
pub use crate::services::deploy::{
    ComposePlan, ComposeSource, ContainerPlan, DeployPlan, Publish, Readiness, RegistryLogin, Released, compose_plan,
    compose_service_names, container_name, merge_env, plan_deploy, readiness,
};
use crate::services::server::executor::{Route, ServerExecutor};
use crate::services::server::host_trace::{self, Op, Outcome as Transported, Trace};
use crate::services::swarm::{ClusterRoute, PlacementTarget};
use crate::services::{log_files, routing, swarm, vault};

const CANCEL_POLL: Duration = Duration::from_secs(1);
const SERVING_CHECK: Duration = Duration::from_secs(20);
pub const NO_SERVER: &str = "Service has no server assigned. Pick a server before deploying.";

#[derive(Queueable)]
pub struct DeployService {
    pub deployment_id: u64,
}

/// Resolves once the deployment is no longer running: cancelled, or force-deleted.
async fn cancelled(deployment_id: u64) {
    loop {
        tokio::time::sleep(CANCEL_POLL).await;
        match Deployment::find(deployment_id).await {
            Ok(Some(deployment)) if deployment.status == DeploymentStatus::Running => {}
            Ok(_) => return,
            Err(error) => tracing::warn!(deployment_id, %error, "could not check for cancellation"),
        }
    }
}

struct Outcome {
    released: Released,
    logs: String,
    error: Option<String>,
    patches: Option<Patched>,
}

/// What a successful deployment keeps about its patches.
struct Patched {
    /// Files now in the checkout; `None` when this deployment did not touch it.
    written: Option<Vec<String>>,
    snapshot: Option<String>,
    count: i32,
    /// Repository blobs to remember on patches that had none.
    seen: Vec<(u64, String)>,
}

enum Stopped {
    Cancelled,
    TimedOut,
}

/// The manager that runs the service's cluster commands and where its tasks may run.
pub(crate) async fn cluster_route(service: &Service, server: &Server) -> Result<ClusterRoute, String> {
    let mut route = match swarm::resolve(server).await {
        Ok(route) => route,
        // A manager that left its cluster is otherwise reported as a lost quorum.
        Err(error) if server.swarm_manager() => return Err(dropped_out(server).await.unwrap_or(error)),
        Err(error) => return Err(error),
    };
    // A stack gets the target only for the services its file does not place itself.
    if service.is_stack() || (service.on_swarm() && service.kind != ServiceKind::Compose) {
        route.target = service.swarm_target_on(server).placement(server)?;
    }
    Ok(route)
}

/// Records the node id of a saved data pin before the plan reads it. A cluster that cannot be read
/// is left for the deployment's own checks to report.
async fn heal_data_pin(service: &mut Service, control: &Server) -> laravel::Result<()> {
    let Ok(mut settings) = service.swarm() else {
        return Ok(());
    };
    if !service.on_swarm() || settings.pinned_node.is_none() {
        return Ok(());
    }
    let Ok(docker) = swarm::docker(control) else {
        return Ok(());
    };
    let Ok(nodes) = swarm::nodes(&docker, None).await else {
        return Ok(());
    };
    if swarm::heal_pin(&mut settings, control, &nodes).await.unwrap_or(false) {
        update!(service {
            swarm_settings: Some(settings.to_json()),
        })
        .await?;
    }
    Ok(())
}

/// Writes the routes on the service's own server, whose Traefik its domains point at, then clears
/// the copy a manager that is not that server may still hold.
async fn publish_routes(service: &Service, server: &Server, control: &Host) -> Result<Vec<String>, String> {
    if control.server.id == server.id {
        return routing::sync(service, &control.link, &control.link).await;
    }
    let ingress = ServerExecutor::new(server)?;
    let mut notes = routing::sync(service, &ingress, &control.link).await?;
    if let Err(error) = routing::remove(service.id, &control.link).await {
        notes.push(format!(
            "An old route file may remain on {}: {error}",
            control.server.name
        ));
    }
    Ok(notes)
}

/// The checkout is not touched by an image rollback, so its commit is carried over.
fn carry_commit(kept: &mut Released, plan: &DeployPlan, source: Option<&Deployment>) {
    if let (DeployPlan::Release { .. }, Some(source)) = (plan, source) {
        kept.commit_sha = source.commit_sha.clone();
    }
}

/// Deploys through the service's server (the live agent host, otherwise SSH); `None` once cancelled.
/// There is deliberately no local fallback: a service without a server is never run on the panel.
async fn deploy(
    service: &Service,
    env_text: &str,
    deployment_id: u64,
    rollback_of: Option<u64>,
    deadline: Instant,
) -> laravel::Result<Option<Outcome>> {
    let refused = |error: String| Outcome {
        released: Released::default(),
        logs: error.clone(),
        error: Some(error),
        patches: None,
    };
    let Some(server_id) = service.server_id else {
        return Ok(Some(refused(NO_SERVER.to_string())));
    };
    let server = Server::query().find_or_fail(server_id).await?;
    let (calls_before, began) = (host_trace::counts().await, std::time::Instant::now());
    // Cluster commands run on a manager, never on the worker the service happens to name.
    let route = if service.runs_on_cluster() {
        match cluster_route(service, &server).await {
            Ok(route) => route,
            Err(error) => return Ok(Some(refused(error))),
        }
    } else {
        ClusterRoute {
            control: server.clone(),
            target: PlacementTarget::Anywhere,
        }
    };
    let mut service = service.clone();
    heal_data_pin(&mut service, &route.control).await?;
    let service = &service;
    let ports = ServicePort::query()
        .filter(ServicePort::service_id.eq(service.id))
        .order_by(ServicePort::id.asc())
        .get()
        .await?;
    let mounts = ServiceMount::query()
        .filter(ServiceMount::service_id.eq(service.id))
        .order_by(ServiceMount::id.asc())
        .get()
        .await?;
    let owner = Project::query().find_or_fail(service.project_id).await?.user_id;
    let source = match rollback_of {
        Some(id) => match Deployment::find(id).await? {
            Some(source) if source.service_id == service.id => Some(source),
            _ => {
                return Ok(Some(refused(
                    "The deployment to roll back to no longer exists.".to_string(),
                )));
            }
        },
        None => None,
    };
    let rollback = source.as_ref().map(|source| Released {
        image_ref: source.image_ref.clone(),
        compose_snapshot: source.compose_snapshot.clone(),
        commit_sha: source.commit_sha.clone(),
        runtime: None,
        swarm: None,
    });
    let patches = match load_patches(service, source.as_ref()).await? {
        Ok(patches) => patches,
        Err(error) => return Ok(Some(refused(error))),
    };
    let preparing = async {
        let (env_text, vault_secrets) = vault::resolve_references(owner, env_text).await?;
        let mut plan = plan_deploy(service, &env_text, deployment_id)?;
        let registry = registry_login(service, owner).await?;
        if let (Some(registry), DeployPlan::Image { container }) = (&registry, &mut plan) {
            container.image = registry.qualify(&container.image);
        }
        apply_options(&mut plan, service, &ports, &mounts)?;
        if let Some(registry) = &registry {
            attach_registry(&mut plan, registry);
        }
        if let Some(release) = &rollback {
            plan = plan.rolled_back(release)?;
        }
        let mut patch_secrets = Vec::new();
        if let Some(set) = plan.patches_mut() {
            patch_secrets.extend(patches.apply.iter().flat_map(PlannedPatch::secrets));
            *set = PatchSet::new(patches.apply, patches.written_before);
        }
        if let DeployPlan::Compose(compose) = &mut plan {
            patch_secrets.extend(patches.previous.iter().flat_map(PlannedPatch::secrets));
            compose.previous_patches = patches.previous;
        }
        let auth = resolve_auth(service, &plan).await?;
        let control = Host::connect(route.control.clone()).await?;
        let via = match control.link.route() {
            Route::Agent => "agent host",
            Route::Ssh => "SSH",
        };
        let mut secrets = secret_values(service, &env_text);
        secrets.extend(vault_secrets.into_iter().filter(|secret| secret.len() >= 3));
        secrets.extend(registry.iter().map(|registry| registry.password.expose().to_string()));
        secrets.extend(patch_secrets);
        Ok::<_, String>((plan, auth, registry, control, via, secrets))
    };
    let prepared = tokio::time::timeout_at(deadline, preparing)
        .await
        .unwrap_or_else(|_| Err("Deployment timed out while connecting to the server.".to_string()));
    let (plan, auth, registry, control, via, mut secrets) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return Ok(Some(refused(error))),
    };

    let (server_executor, executor) = (&control.link, &control.commands);

    secrets.extend(auth.iter().flat_map(RepositoryAuth::secrets));
    let mut log = DeployLog::new(deployment_id, secrets).for_user(owner);
    log.step(format!("Deploying via {via}")).await;
    if let Some(note) = patches.note {
        log.step(note).await;
    }
    // Recorded before anything is written, so a crash cannot lose track of a file.
    if let Some(set) = plan.patches() {
        remember_paths(
            service.id,
            set.owned().iter().map(|path| path.as_str().to_string()).collect(),
        )
        .await?;
    }
    let swap = Swap::for_service(service.id);
    // Dropping the deploy future stops further steps and kills the local command or SSH client...
    let result = tokio::select! {
        result = async {
            if stop_orphaned_task(server_executor, service.id).await? {
                log.step("Stopped the task an interrupted deployment left on the host").await;
            }
            // A live host takes a standalone application as one task, routing included.
            if plan.swarm().is_none() && !service.runs_on_cluster() {
                let work = ApplicationDeploy {
                    service,
                    server: &server,
                    plan: &plan,
                    link: server_executor,
                    executor,
                    auth: auth.as_ref(),
                    registry: registry.as_ref(),
                    swap: &swap,
                };
                if let Some(mut kept) = Box::pin(deploy_application(&work, &mut log)).await? {
                    carry_commit(&mut kept, &plan, source.as_ref());
                    return Ok(kept);
                }
                // As does a compose project that is not a stack.
                if let Some(kept) = Box::pin(deploy_compose(&work, &mut log)).await? {
                    return Ok(kept);
                }
            }
            let swarm_release = match plan.swarm() {
                Some(_) => {
                    let work = SwarmDeploy {
                        service,
                        server: &server,
                        plan: &plan,
                        control: &control,
                        target: &route.target,
                        registry: registry.as_ref(),
                        auth: auth.as_ref(),
                        swap: &swap,
                    };
                    Some(Box::pin(execute_swarm(&work, &mut log)).await?)
                }
                None => {
                    if let Some(registry) = registry.as_ref().filter(|_| !signs_in_on_rollout(&plan)) {
                        registry_sign_in(registry, server_executor, executor, &swap, &mut log).await?;
                    }
                    let done = execute(
                        &plan,
                        executor,
                        auth.as_ref(),
                        &swap,
                        server_executor,
                        service.is_stack().then_some(&route),
                        registry.as_ref(),
                        &mut log,
                    )
                    .await;
                    // Restored compose containers are new ones, which have to rejoin the proxy network.
                    if done.is_err()
                        && matches!(&plan, DeployPlan::Compose(compose) if !compose.stack)
                        && let Err(error) = routing::sync(service, server_executor, server_executor).await
                    {
                        log.step(format!("Domain routing was not updated: {error}")).await;
                    }
                    done?;
                    None
                }
            };
            // The service is up either way, so a routing problem is reported without failing it.
            match publish_routes(service, &server, &control).await {
                Ok(notes) => {
                    for note in notes {
                        log.step(note).await;
                    }
                }
                Err(error) => log.step(format!("Domain routing was not updated: {error}")).await,
            }
            let mut kept = match swarm_release {
                Some(kept) => kept,
                None => released(&plan, executor, server_executor).await,
            };
            carry_commit(&mut kept, &plan, source.as_ref());
            Ok::<Released, String>(kept)
        } => Ok(result),
        () = cancelled(deployment_id) => Err(Stopped::Cancelled),
        () = tokio::time::sleep_until(deadline) => Err(Stopped::TimedOut),
    };

    let result = match result {
        Ok(result) => Some(result),
        Err(stopped) => {
            if let Some(swarm) = plan.swarm() {
                // Nothing is undone under a task that may still be changing the cluster.
                if let Err(error) = swap.stop_host_task().await {
                    tracing::warn!(deployment_id, %error, "could not stop the deployment task on the host");
                    log.step(format!("Could not stop the deployment task on the host: {error}"))
                        .await;
                } else {
                    match abandon_swarm(&OsCli::new(executor).docker(), swarm, &swap).await {
                        Ok(Some(done)) => log.step(done).await,
                        Ok(None) => {}
                        Err(error) => {
                            tracing::warn!(deployment_id, %error, "could not undo the Swarm rollout");
                            log.step(format!(
                                "Could not undo the Swarm rollout, check {}: {error}",
                                swarm.service
                            ))
                            .await;
                        }
                    }
                }
            } else if let DeployPlan::Compose(compose) = &plan {
                let access = Access {
                    link: server_executor,
                    executor,
                    auth: auth.as_ref(),
                    swap: &swap,
                };
                match abandon_compose(compose, &access, &mut log).await {
                    Ok(Some(done)) => {
                        log.step(done).await;
                        // Restored containers are new ones, which have to rejoin the proxy network.
                        if let Err(error) = routing::sync(service, server_executor, server_executor).await {
                            log.step(format!("Domain routing was not updated: {error}")).await;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(deployment_id, %error, "could not undo the compose deployment");
                        log.step(format!("Could not undo the compose deployment: {error}"))
                            .await;
                    }
                }
            } else if let Err(error) = swap.stop_host_task().await {
                tracing::warn!(deployment_id, %error, "could not stop the rollout on the host");
                log.step(format!(
                    "Could not stop the rollout on the host, check its containers: {error}"
                ))
                .await;
            } else if let DeployPlan::App { container, .. }
            | DeployPlan::Image { container }
            | DeployPlan::Release { container }
            | DeployPlan::Database { container, .. } = &plan
            {
                match abandon_rollout(&OsCli::new(executor).docker(), &container.name, &swap).await {
                    Ok(Some(done)) => log.step(done).await,
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(deployment_id, %error, "could not undo the rollout");
                        let name = &container.name;
                        log.step(format!("Could not undo the rollout, check container {name}: {error}"))
                            .await;
                    }
                }
            }
            match stopped {
                Stopped::Cancelled => None,
                Stopped::TimedOut => Some(Err(format!(
                    "Deployment timed out after {}s.",
                    laravel::config().section::<Timeouts>().deploy().as_secs()
                ))),
            }
        }
    };

    for failure in swap.remove_keys().await {
        tracing::warn!(deployment_id, %failure, "a deploy key was not removed");
        log.step(format!("Warning: {failure}")).await;
    }

    if result.is_some() {
        let link = server_executor;
        let mut trace = Trace::measured(Op::Deploy, Some(link.host_ref()))
            .await
            .counting_from(calls_before, began);
        trace.set_path(link.link_path().await);
        trace.set_reason(link.why_not_task().await);
        log.step(trace.summary()).await;
        trace.finish(match &result {
            Some(Ok(_)) => Transported::Ok,
            _ => Transported::Err,
        });
    }

    Ok(result.map(|result| {
        let (released, error) = match result {
            Ok(released) => (released, None),
            Err(error) => (Released::default(), Some(log.redact(&error))),
        };
        let patched = match (&error, plan.patches(), &source) {
            (Some(_), ..) => None,
            (None, Some(set), _) => Some(Patched {
                written: Some(set.writes().iter().map(|path| path.as_str().to_string()).collect()),
                snapshot: PlannedPatch::snapshot(&set.apply, matches!(plan, DeployPlan::Compose(_))),
                count: i32::try_from(set.apply.len()).unwrap_or(i32::MAX),
                // A rollback runs an older commit, whose blobs are not what a patch was written for.
                seen: if source.is_none() { set.seen_blobs() } else { Vec::new() },
            }),
            // An image rollback runs what was already patched.
            (None, None, Some(source)) if matches!(plan, DeployPlan::Release { .. }) => Some(Patched {
                written: None,
                snapshot: source.patches_snapshot.as_ref().map(|kept| kept.as_str().to_string()),
                count: source.patch_count,
                seen: Vec::new(),
            }),
            (None, None, _) => None,
        };
        match &error {
            Some(error) => log.output(error),
            None => log.replace_heading("==> Deploying via", "==> Deployed via"),
        }
        Outcome {
            released,
            logs: log.contents(),
            error,
            patches: patched,
        }
    }))
}

struct LoadedPatches {
    apply: Vec<PlannedPatch>,
    written_before: Vec<PatchPath>,
    previous: Vec<PlannedPatch>,
    note: Option<String>,
}

/// The patches this deployment applies: the saved ones, or for a rollback the ones its source ran
/// with. The inner error fails the deployment with a message.
async fn load_patches(
    service: &Service,
    source: Option<&Deployment>,
) -> laravel::Result<Result<LoadedPatches, String>> {
    let mut loaded = LoadedPatches {
        apply: Vec::new(),
        written_before: service
            .patched_paths
            .iter()
            .flat_map(|paths| paths.iter())
            .filter_map(|path| PatchPath::parse(path).ok())
            .collect(),
        previous: Vec::new(),
        note: None,
    };
    if !service.takes_patches() {
        return Ok(Ok(loaded));
    }
    let apply = match source {
        Some(source) => match (&source.patches_snapshot, service.kind) {
            (Some(kept), ServiceKind::Compose) => PlannedPatch::from_snapshot(kept.as_str()),
            _ => Ok(Vec::new()),
        },
        None => ServicePatch::query()
            .filter(ServicePatch::service_id.eq(service.id) & ServicePatch::enabled.eq(true))
            .order_by(ServicePatch::path.asc())
            .get()
            .await?
            .iter()
            .map(PlannedPatch::of)
            .collect(),
    };
    loaded.apply = match apply {
        Ok(apply) => apply,
        Err(error) => return Ok(Err(error)),
    };
    if service.kind == ServiceKind::Compose {
        let running = Deployment::query()
            .filter(Deployment::service_id.eq(service.id) & Deployment::status.eq(DeploymentStatus::Succeeded))
            .order_by(Deployment::id.desc())
            .first()
            .await?;
        if let Some(kept) = running.and_then(|running| running.patches_snapshot) {
            match PlannedPatch::from_snapshot(kept.as_str()) {
                Ok(previous) => loaded.previous = previous,
                Err(error) => loaded.note = Some(format!("Warning: {error} A restore would be unpatched.")),
            }
        }
    }
    Ok(Ok(loaded))
}

async fn remember_paths(service_id: u64, paths: Vec<String>) -> laravel::Result<()> {
    let mut service = Service::query().find_or_fail(service_id).await?;
    let paths = (!paths.is_empty()).then_some(paths);
    if service.patched_paths.as_deref() != paths.as_ref() {
        update!(service { patched_paths: paths }).await?;
    }
    Ok(())
}

/// Records the repository blob first seen under a patch. The ids come back from the host's report,
/// which must not reach another service's patches.
pub async fn remember_blobs(service_id: u64, seen: Vec<(u64, String)>) -> laravel::Result<()> {
    for (id, blob) in seen {
        if let Some(mut patch) = ServicePatch::find(id).await?
            && patch.service_id == service_id
            && patch.base_blob.is_none()
        {
            update!(patch { base_blob: Some(blob) }).await?;
        }
    }
    Ok(())
}

async fn keep_patches(service_id: u64, deployment_id: u64, patched: Patched) -> laravel::Result<()> {
    if let Some(written) = patched.written {
        remember_paths(service_id, written).await?;
    }
    remember_blobs(service_id, patched.seen).await?;
    if let Some(mut deployment) = Deployment::find(deployment_id).await? {
        update!(deployment {
            patches_snapshot: patched.snapshot.as_deref(),
            patch_count: patched.count,
        })
        .await?;
    }
    Ok(())
}

/// The credentials of the registry chosen for the service, which only its owner may use.
async fn registry_login(service: &Service, owner: u64) -> Result<Option<RegistryLogin>, String> {
    let Some(id) = service.registry_id else {
        return Ok(None);
    };
    let registry = Registry::query()
        .filter(Registry::id.eq(id) & Registry::user_id.eq(owner))
        .first()
        .await
        .map_err(|error| format!("Could not load the registry: {error}"))?
        .ok_or("The service's registry no longer exists.")?;

    Ok(Some(RegistryLogin::new(
        &registry.registry_url,
        &registry.username,
        registry.password.as_str(),
    )))
}

#[job(queue = "deploys", timeout = laravel::config().section::<Timeouts>().deploy_job())]
impl DeployService {
    pub async fn handle(self) -> laravel::Result<()> {
        let Some(queued) = Deployment::find(self.deployment_id).await? else {
            return Ok(());
        };
        let service_id = queued.service_id;
        // Boxed: the deploy future is large enough to matter on a worker's stack.
        tokio::select! {
            ran = Box::pin(self.run(queued)) => ran?,
            never = recovery::deployment_heartbeat(self.deployment_id) => match never {},
        }
        promote_pending(service_id).await;

        Ok(())
    }

    async fn run(&self, queued: Deployment) -> laravel::Result<()> {
        let deployment_id = self.deployment_id;
        laravel::context::add("deployment_id", deployment_id);
        let deadline = Instant::now() + laravel::config().section::<Timeouts>().deploy();
        let mut service = Service::query().find_or_fail(queued.service_id).await?;
        let env_text = deployment_env(&service).await?;

        let claimed = db::transaction_with_attempts(3, async |_| {
            let Some(mut deployment) = lock_in(deployment_id, &[DeploymentStatus::Queued]).await? else {
                return Ok(false);
            };
            update!(deployment {
                status: DeploymentStatus::Running,
                started_at: Some(laravel::now()),
            })
            .await?;
            let mut service = Service::query().find_or_fail(deployment.service_id).await?;
            update!(service {
                status: ServiceStatus::Building,
            })
            .await?;

            Ok(true)
        })
        .await?;
        if !claimed {
            return Ok(());
        }
        service.status = ServiceStatus::Building;
        if needs_password(&service, &env_text) {
            let password = generate_password();
            update!(service {
                db_password_encrypted: Some(password.as_str()),
            })
            .await?;
        }

        let outcome = Box::pin(deploy(
            &service,
            &env_text,
            deployment_id,
            queued.rollback_of_id,
            deadline,
        ))
        .await?;
        let Some(Outcome {
            released,
            logs,
            error,
            patches,
        }) = outcome
        else {
            return Ok(());
        };

        let (status, final_status, summary) = match error {
            None => (
                DeploymentStatus::Succeeded,
                "succeeded",
                format!("Service {} deployed and running.", service.name),
            ),
            Some(error) => (DeploymentStatus::Failed, "failed", error),
        };
        let serving = status == DeploymentStatus::Failed && still_serving(&service).await;
        if !finish(deployment_id, &DeploymentStatus::ACTIVE, status, &logs, serving).await? {
            return Ok(());
        }
        if status == DeploymentStatus::Succeeded {
            if let Some(runtime) = released.runtime.clone() {
                let mut service = Service::query().find_or_fail(service.id).await?;
                update!(service { runtime: Some(runtime) }).await?;
            }
            keep_swarm_record(&service, deployment_id, &released).await?;
            keep_release(deployment_id, service.kind, released).await?;
            if let Some(patched) = patches {
                keep_patches(service.id, deployment_id, patched).await?;
            }
        }
        announce(&service, deployment_id, final_status, summary, serving).await;

        Ok(())
    }

    // A job that dies mid-way would otherwise leave an active deployment that blocks every later one...
    pub async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        fail(self.deployment_id, &DeploymentStatus::ACTIVE, failure_detail(error)).await
    }
}

/// Fails a deployment still in one of `from`, keeping its log, and queues any held push.
pub async fn fail(deployment_id: u64, from: &[DeploymentStatus], detail: String) -> laravel::Result<()> {
    let Some(deployment) = Deployment::find(deployment_id).await? else {
        return Ok(());
    };
    let progress = log_files::read(deployment.log_path.as_deref()).await;
    let logs = match progress.trim_end() {
        "" => detail.clone(),
        progress => format!("{progress}\n{detail}"),
    };
    let Some(service) = Service::find(deployment.service_id).await? else {
        return Ok(());
    };
    // Bounded: an unreachable host must not stall the recovery of other deployments.
    let serving = tokio::time::timeout(SERVING_CHECK, still_serving(&service))
        .await
        .unwrap_or(false);
    if finish(deployment_id, from, DeploymentStatus::Failed, &logs, serving).await? {
        announce(&service, deployment_id, "failed", detail, serving).await;
    }
    promote_pending(service.id).await;

    Ok(())
}

fn failure_detail(error: &laravel::Error) -> String {
    let message = error.to_string();
    if message.contains("has been attempted more than its") {
        "Deployment failed: the worker stopped or lost its lease before the previous step finished. Deploy again."
            .to_string()
    } else {
        message
    }
}

async fn promote_pending(service_id: u64) {
    if let Err(error) = start_pending(service_id).await {
        tracing::warn!(service_id, %error, "the pending push was not queued");
    }
}

/// Whether an earlier deployment is still running on the host after a failed one. An unreachable
/// server counts as not serving.
async fn still_serving(service: &Service) -> bool {
    if service.last_deployed_at.is_none() {
        return false;
    }
    match is_serving(service).await {
        Ok(serving) => serving,
        Err(error) => {
            tracing::warn!(service_id = service.id, %error, "could not check whether the service is still up");
            false
        }
    }
}

async fn announce(service: &Service, deployment_id: u64, status: &str, summary: String, serving: bool) {
    if status == "failed" && !serving {
        let _ = ServiceDown {
            service_id: service.id,
            reason: summary.clone(),
        }
        .dispatch()
        .await;
    }
    if let Ok(Some(project)) = Project::find(service.project_id).await {
        let _ = DeploymentFinished {
            user_id: project.user_id,
            service_id: service.id,
            service_name: service.name.clone(),
            deployment_id,
            status: status.to_string(),
            summary,
        }
        .dispatch()
        .await;
    }
}

/// What a Swarm rollout ended as, on the deployment and on the service it belongs to.
async fn keep_swarm_record(service: &Service, deployment_id: u64, released: &Released) -> laravel::Result<()> {
    let Some(record) = &released.swarm else {
        return Ok(());
    };
    update!(Deployment::query().filter(Deployment::id.eq(deployment_id)) {
        swarm_service_version: Some(record.service_version as i64),
        swarm_update_state: Some(record.update_state.clone()),
    })
    .await?;
    let mut service = Service::query().find_or_fail(service.id).await?;
    let mut swarm_settings = service.swarm_settings.clone();
    if let Ok(mut settings) = service.swarm()
        && let Some(node) = &record.pinned_node
        && settings
            .pinned_node
            .as_deref()
            .is_none_or(|saved| saved.eq_ignore_ascii_case(node))
    {
        settings.pinned_node = record.pinned_node.clone();
        settings.pinned_node_id = record.pinned_node_id.clone();
        settings.pinned_server_id = record.pinned_server_id;
        swarm_settings = Some(settings.to_json());
    }
    update!(service {
        swarm_last_update_state: Some(record.update_state.clone()),
        swarm_image_digest: record.image_digest.clone(),
        swarm_settings: swarm_settings,
    })
    .await?;
    Ok(())
}

async fn keep_release(deployment_id: u64, kind: ServiceKind, released: Released) -> laravel::Result<()> {
    let rollbackable = released.can_roll_back(kind);
    update!(Deployment::query().filter(Deployment::id.eq(deployment_id)) {
        image_ref: released.image_ref,
        compose_snapshot: released.compose_snapshot,
        commit_sha: released.commit_sha,
        rollbackable: rollbackable,
        updated_at: laravel::now(),
    })
    .await?;

    Ok(())
}

/// Records the outcome unless the deployment was cancelled or removed in the meantime.
async fn finish(
    deployment_id: u64,
    from: &[DeploymentStatus],
    status: DeploymentStatus,
    logs: &str,
    serving: bool,
) -> laravel::Result<bool> {
    db::transaction_with_attempts(3, async |_| {
        let Some(mut deployment) = lock_in(deployment_id, from).await? else {
            return Ok(false);
        };
        deploy_log::store(&mut deployment, logs).await?;
        update!(deployment {
            status: status,
            finished_at: Some(laravel::now()),
        })
        .await?;

        let mut service = Service::query().find_or_fail(deployment.service_id).await?;
        if status == DeploymentStatus::Succeeded {
            update!(service {
                status: ServiceStatus::Running,
                last_deployed_at: Some(laravel::now()),
            })
            .await?;
        } else {
            update!(service {
                status: if serving {
                    ServiceStatus::Running
                } else {
                    ServiceStatus::Failed
                },
            })
            .await?;
        }

        Ok(true)
    })
    .await
}

pub(crate) async fn deployment_env(service: &Service) -> laravel::Result<String> {
    let environment = Environment::query()
        .filter(Environment::project_id.eq(service.project_id))
        .filter(match service.environment_id {
            Some(id) => Environment::id.eq(id),
            None => Environment::name.eq("production"),
        })
        .first()
        .await?;
    let shared = environment.and_then(|env| env.env_vars_encrypted);

    Ok(merge_env(
        shared.as_ref().map(|vars| vars.as_str()),
        service.env_vars_encrypted.as_ref().map(|vars| vars.as_str()),
    ))
}
