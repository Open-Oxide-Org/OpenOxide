//! Starting, stopping and restarting what a service runs. Callers authorize the service first.

use std::time::Duration;

use host_tasks::{
    ComposeAction, ComposeFiles, HostTask, LifecycleReport, LifecycleTarget, ServiceLifecycle, TaskEvent,
};
use laravel::cache;
use laravel::http::StatusCode;
use laravel::model::update;
use laravel::prelude::*;
use os::docker::DockerCli;
use os::exec::ExecError;

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::jobs::deploy_service::{ComposePlan, compose_plan, container_name};
use crate::models::{Deployment, DeploymentStatus, Service, ServiceKind, ServiceStatus, User};
use crate::services::deploy::swarm::settings::ModeKind;
use crate::services::deploy::{
    has_stale_network_container, is_stale_network_error, recreate_on_current_network, restart_stack, stack_services,
};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::tasks::{self, HostCallError};
use crate::services::swarm;

pub(crate) const CONTAINER_TIMEOUT: Duration = Duration::from_secs(60);
/// `up` waits for `depends_on` health checks; this stays inside the two minute operation lock.
const RECREATE_TIMEOUT: Duration = Duration::from_secs(100);
/// What a whole operation handed to the host is given, inside the same lock.
const TASK_TIMEOUT: Duration = Duration::from_secs(115);

/// What an operation did beyond what was asked, for the person who asked.
pub(crate) type Notice = Option<&'static str>;

const RECREATED: &str = "Containers were attached to a deleted Docker network, so they were recreated on the current one. Volumes were kept.";

pub(crate) fn host_unavailable(message: &str) -> laravel::Error {
    ApiError::response(StatusCode::CONFLICT, "host_unavailable", message)
}

pub(crate) fn remote_failed(action: &str, error: ExecError) -> laravel::Error {
    ApiError::response(
        StatusCode::BAD_GATEWAY,
        "remote_failed",
        format!("docker {action} failed: {error}"),
    )
}

#[derive(Clone, Copy)]
pub(crate) enum ContainerOperation {
    Start,
    Stop,
    Restart,
}

impl ContainerOperation {
    /// A compose stack is addressed as its project; everything else is one named container.
    async fn run(self, executor: &ServerExecutor, service: &Service) -> laravel::Result<Notice> {
        let docker = executor.docker(CONTAINER_TIMEOUT);
        let action = match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        };
        if let Some(done) = self.in_one_task(executor, service, action).await {
            return done;
        }
        if service.on_swarm() && service.kind != ServiceKind::Compose {
            let stack = crate::services::deploy::swarm::stack_name(service.id as i64);
            let done = match self {
                Self::Start => {
                    let replicas = u32::try_from(service.desired_replicas().max(1)).unwrap_or(u32::MAX);
                    scale_swarm(&docker, service, &stack, replicas, action).await
                }
                // Scaling to none keeps the spec, networks and volumes, and `services.replicas` keeps the count.
                Self::Stop => scale_swarm(&docker, service, &stack, 0, action).await,
                Self::Restart => restart_stack(&docker, &stack)
                    .await
                    .map_err(|error| remote_failed(action, error)),
            };
            return done.map(|()| None);
        }
        let result = if service.kind == ServiceKind::Compose {
            let stack = stack(service)?;
            // Swarm has no stop: removing the stack is how it stops, and a deploy brings it back.
            if stack.stack {
                let done = match self {
                    Self::Start => Err(deploy_to_start()),
                    Self::Stop => docker
                        .stacks()
                        .remove(&stack.project)
                        .run()
                        .await
                        .map(drop)
                        .map_err(|error| remote_failed(action, error)),
                    Self::Restart => restart_stack(&docker, &stack.project)
                        .await
                        .map_err(|error| remote_failed(action, error)),
                };
                return done.map(|()| None);
            }
            if !matches!(self, Self::Stop) {
                return self.run_compose(executor, &stack, action).await;
            }
            let compose = docker.compose();
            let stop = compose.stop().project(stack.project);
            stop.file(stack.file).env_file(stack.env_path).run().await
        } else {
            let container = docker.container(container_name(service.id));
            match self {
                Self::Start => container.start().run().await,
                Self::Stop => container.stop().run().await,
                Self::Restart => container.restart().run().await,
            }
        };
        result.map(|_| None).map_err(|error| remote_failed(action, error))
    }

    /// The operations that take several commands, run by the host in one call. `None` for one that
    /// is a single command anyway, or a host that cannot take the task, with nothing changed.
    async fn in_one_task(
        self,
        executor: &ServerExecutor,
        service: &Service,
        action: &str,
    ) -> Option<laravel::Result<Notice>> {
        if !tasks::takes_tasks(executor).await {
            return None;
        }
        let target = match self.task_target(service) {
            Ok(target) => target?,
            Err(error) => return Some(Err(error)),
        };
        let task: HostTask = ServiceLifecycle { target }.into();
        let failed = |reason: String| {
            ApiError::response(
                StatusCode::BAD_GATEWAY,
                "remote_failed",
                format!("docker {action} failed: {reason}"),
            )
        };
        let mut on_event = |_: &TaskEvent| {};
        let ran = tasks::on_link(executor, &task, laravel::str::random(32), &mut on_event);
        // Dropping the call cancels it on the host.
        let report = match tokio::time::timeout(TASK_TIMEOUT, ran).await {
            Ok(Ok(report)) => report?,
            Ok(Err(error)) => return Some(Err(failed(error.to_string()))),
            Err(_) => return Some(Err(failed(HostCallError::TimedOut(TASK_TIMEOUT).to_string()))),
        };
        Some(match serde_json::from_value(report) {
            Ok(LifecycleReport::Done) => Ok(None),
            Ok(LifecycleReport::Recreated) => Ok(Some(RECREATED)),
            Ok(LifecycleReport::NotDeployed) => Err(not_deployed()),
            Err(error) => Err(failed(format!("Unreadable task report: {error}"))),
        })
    }

    fn task_target(self, service: &Service) -> laravel::Result<Option<LifecycleTarget>> {
        if service.on_swarm() && service.kind != ServiceKind::Compose {
            let stack = crate::services::deploy::swarm::stack_name(service.id as i64);
            let replicas = match self {
                Self::Restart => return Ok(Some(LifecycleTarget::RestartStack { stack })),
                Self::Start => u32::try_from(service.desired_replicas().max(1)).unwrap_or(u32::MAX),
                Self::Stop => 0,
            };
            ensure_replicated(service)?;
            return Ok(Some(LifecycleTarget::Scale { stack, replicas }));
        }
        if service.kind != ServiceKind::Compose {
            return Ok(None);
        }
        let plan = stack(service)?;
        let action = match self {
            Self::Stop => return Ok(None),
            Self::Restart if plan.stack => {
                return Ok(Some(LifecycleTarget::RestartStack { stack: plan.project }));
            }
            // Refused without asking the host.
            Self::Start if plan.stack => return Ok(None),
            Self::Start => ComposeAction::Start,
            Self::Restart => ComposeAction::Restart,
        };
        Ok(Some(LifecycleTarget::Compose {
            files: ComposeFiles {
                project: plan.project,
                file: plan.file,
                env_path: plan.env_path,
            },
            action,
            recreate_secs: u32::try_from(RECREATE_TIMEOUT.as_secs()).unwrap_or(u32::MAX),
        }))
    }

    /// Starts or restarts a compose project, recreating it when Docker cannot because its network is gone.
    async fn run_compose(self, executor: &ServerExecutor, plan: &ComposePlan, action: &str) -> laravel::Result<Notice> {
        let docker = executor.docker(CONTAINER_TIMEOUT);
        let attempt = async || {
            let compose = docker.compose();
            if let Self::Start = self {
                let start = compose.start().project(&plan.project);
                start.file(&plan.file).env_file(&plan.env_path).run().await
            } else {
                let restart = compose.restart(Vec::<String>::new()).project(&plan.project);
                restart.file(&plan.file).env_file(&plan.env_path).run().await
            }
        };

        if !has_stale_network_container(&docker, plan).await {
            match attempt().await {
                Ok(_) => return Ok(None),
                // Compose may report a dependency failure instead of the daemon's network error.
                Err(error)
                    if !is_stale_network_error(&error.to_string())
                        && !has_stale_network_container(&docker, plan).await =>
                {
                    return Err(remote_failed(action, error));
                }
                Err(_) => {}
            }
        }

        tracing::warn!(project = %plan.project, "recreating compose containers attached to a deleted Docker network");
        let failed = |error: String| {
            ApiError::response(
                StatusCode::BAD_GATEWAY,
                "remote_failed",
                format!(
                    "docker {action} failed: containers are attached to a deleted Docker network, \
                     and recreating them with docker compose up failed: {error}"
                ),
            )
        };
        recreate_on_current_network(executor, plan, RECREATE_TIMEOUT)
            .await
            .map_err(failed)?;
        // `up` leaves healthy containers running, which a restart was asked to cycle.
        if let Self::Restart = self {
            attempt().await.map_err(|error| failed(error.to_string()))?;
        }
        Ok(Some(RECREATED))
    }
}

/// Only a replicated service has a task count to set.
fn ensure_replicated(service: &Service) -> laravel::Result<()> {
    let settings = service
        .swarm()
        .map_err(|error| ApiError::response(StatusCode::CONFLICT, "invalid_swarm_settings", error))?;
    if settings.mode_kind() != ModeKind::Replicated {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "not_replicated",
            "Global and job services cannot be stopped or started; they run one task per node or per completion.",
        ));
    }
    Ok(())
}

fn not_deployed() -> laravel::Error {
    ApiError::response(
        StatusCode::CONFLICT,
        "deploy_to_start",
        "This service is not deployed on Swarm yet. Deploy it first.",
    )
}

/// Changes a deployed Swarm service's task count without touching the replica count it has saved.
pub(crate) async fn scale_swarm(
    docker: &DockerCli,
    service: &Service,
    stack: &str,
    replicas: u32,
    action: &str,
) -> laravel::Result<()> {
    ensure_replicated(service)?;

    let name = format!("{stack}_app");
    let deployed = stack_services(docker, stack)
        .await
        .map_err(|error| remote_failed(action, error))?;
    if !deployed.contains(&name) {
        return Err(not_deployed());
    }

    docker
        .services()
        .scale()
        .service(&name, replicas)
        .detach()
        .run()
        .await
        .map(drop)
        .map_err(|error| remote_failed(action, error))
}

/// A Swarm stack stops by being removed, so only a deployment brings it back.
pub(crate) fn deploy_to_start() -> laravel::Error {
    ApiError::response(
        StatusCode::CONFLICT,
        "deploy_to_start",
        "A Swarm stack is started by deploying it.",
    )
}

pub(crate) fn stack(service: &Service) -> laravel::Result<ComposePlan> {
    compose_plan(service, "").map_err(|error| ApiError::response(StatusCode::CONFLICT, "invalid_compose_source", error))
}

/// Stops or restarts the container while holding the service's operation lock, so a deployment
/// cannot start underneath it.
pub(crate) async fn operate_container(
    service: &mut Service,
    executor: &ServerExecutor,
    operation: ContainerOperation,
    status: ServiceStatus,
) -> laravel::Result<Notice> {
    let busy = || {
        ApiError::response(
            StatusCode::CONFLICT,
            "deployment_in_progress",
            "Another operation on this service is in progress.",
        )
    };

    cache::lock(&actions::deployments::operation_lock(service.id), 2.minutes())?
        .get(async || {
            let deploying = Deployment::query()
                .filter(Deployment::service_id.eq(service.id) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
                .exists()
                .await?;
            if deploying {
                return Err(busy());
            }
            let notice = operation.run(executor, service).await?;
            update!(service { status: status }).await?;
            Ok(notice)
        })
        .await?
        .ok_or_else(busy)
}

/// The executor for the server that operates the service, which must have its server loaded.
/// Never the panel host itself.
pub(crate) async fn executor_for(service: &Service) -> laravel::Result<ServerExecutor> {
    let server = service
        .server
        .try_loaded()
        .and_then(|server| server.as_ref())
        .ok_or_else(|| host_unavailable("Service has no server assigned."))?;
    // Cluster workloads are operated from a manager, which may not be the server the service names.
    let control;
    let server = if service.runs_on_cluster() {
        control = swarm::resolve(server)
            .await
            .map_err(|error| host_unavailable(&error))?
            .control;
        &control
    } else {
        server
    };
    ServerExecutor::new(server).map_err(|error| host_unavailable(&error))
}

pub async fn start(user: &User, service_id: u64) -> laravel::Result<Service> {
    operate(user, service_id, ContainerOperation::Start, ServiceStatus::Running).await
}

pub async fn restart(user: &User, service_id: u64) -> laravel::Result<Notice> {
    operate_noting(user, service_id, ContainerOperation::Restart, ServiceStatus::Running)
        .await
        .map(|(_, notice)| notice)
}

pub async fn stop(user: &User, service_id: u64) -> laravel::Result<Service> {
    operate(user, service_id, ContainerOperation::Stop, ServiceStatus::Stopped).await
}

pub(crate) async fn operate(
    user: &User,
    service_id: u64,
    operation: ContainerOperation,
    status: ServiceStatus,
) -> laravel::Result<Service> {
    operate_noting(user, service_id, operation, status)
        .await
        .map(|(service, _)| service)
}

async fn operate_noting(
    user: &User,
    service_id: u64,
    operation: ContainerOperation,
    status: ServiceStatus,
) -> laravel::Result<(Service, Notice)> {
    let mut service = Service::query().with(Service::server).find_or_fail(service_id).await?;
    let executor = executor_for(&service).await?;
    let notice = operate_container(&mut service, &executor, operation, status).await?;

    let action = match operation {
        ContainerOperation::Start => "service.started",
        ContainerOperation::Stop => "service.stopped",
        ContainerOperation::Restart => "service.restarted",
    };
    AuditRecorded::on(user, action, &service).maybe_detail(notice).await;
    Ok((service, notice))
}
