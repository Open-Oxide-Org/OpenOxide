//! A standalone application deployed by its host in one task, from source or image to route.

use host_tasks::{
    ApplicationBuild, ApplicationRollout, BuildRecipe, DeployApplication, DeployApplicationReport, ImageSource,
    ManifestRead, ReleaseProbe, RouteOutcome, RoutePublication, Secret,
};
use os::exec::CommandExecutor;

use super::detect;
use super::execute::{MANIFEST_BYTES, git_source, sign_in, spec, upload_drop};
use super::plan::{ContainerPlan, DeployPlan, Released};
use super::registry::RegistryLogin;
use super::rollout::Swap;
use super::rollout_task;
use super::source::RepositoryAuth;
use crate::config::timeouts::Timeouts;
use crate::jobs::deploy_log::DeployLog;
use crate::models::{Server, Service};
use crate::services::agent::types::{TRAEFIK_HOST_DIR, TRAEFIK_NETWORK};
use crate::services::proxy;
use crate::services::routing::{self, ContainerRoutes};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::tasks;

pub(crate) struct ApplicationDeploy<'a> {
    pub service: &'a Service,
    pub server: &'a Server,
    pub plan: &'a DeployPlan,
    pub link: &'a ServerExecutor,
    pub executor: &'a CommandExecutor,
    pub auth: Option<&'a RepositoryAuth>,
    pub registry: Option<&'a RegistryLogin>,
    pub swap: &'a Swap,
}

/// Deploys and routes an application or image in one call. `None` when the plan is of another
/// kind or the host cannot take the task, with nothing started.
pub(crate) async fn deploy_application(
    deploy: &ApplicationDeploy<'_>,
    log: &mut DeployLog,
) -> Result<Option<Released>, String> {
    let (container, source) = match deploy.plan {
        DeployPlan::App { container, .. } => (container, ImageSource::Built),
        DeployPlan::Image { container } => (container, ImageSource::Pulled),
        DeployPlan::Release { container } => (container, ImageSource::Kept),
        DeployPlan::Compose(_) | DeployPlan::Database { .. } => return Ok(None),
    };
    // Asked before anything is uploaded or written for the task.
    if !tasks::takes_tasks(deploy.link).await {
        return Ok(None);
    }
    let routes = match routing::container_routes(deploy.service, deploy.server).await {
        Ok(routes) => Some(routes),
        Err(error) => {
            log.step(format!("Domain routing was not updated: {error}")).await;
            None
        }
    };
    let task = task(deploy, container, source, routes.as_ref(), log).await?;
    let result = rollout_task::on_linked_host(deploy.link, task, deploy.swap, log).await;
    let Some(result) = result.transpose() else {
        return Ok(None);
    };
    let report = rollout_task::undo_cut_off(deploy.executor, &container.name, result, deploy.swap, log).await?;
    deploy.swap.forget_keys();
    if let Some(routes) = routes {
        finish_routing(deploy, &routes, &report, log).await;
    }
    Ok(Some(released(deploy.plan, report)))
}

async fn task(
    deploy: &ApplicationDeploy<'_>,
    container: &ContainerPlan,
    source: ImageSource,
    routes: Option<&ContainerRoutes>,
    log: &mut DeployLog,
) -> Result<DeployApplication, String> {
    let mut build_first = None;
    let mut release = ReleaseProbe {
        image_id: matches!(deploy.plan, DeployPlan::Image { .. }),
        ..ReleaseProbe::default()
    };
    if let DeployPlan::App {
        dir,
        source_dir,
        drop,
        build,
        builder,
        notes,
        ..
    } = deploy.plan
    {
        let source = match drop {
            Some(drop) => upload_drop(deploy.link, deploy.executor, dir, drop, deploy.swap, log).await?,
            None => git_source(deploy.plan, deploy.executor, deploy.auth, deploy.swap)
                .ok_or("The service has no source to build.")?,
        };
        build_first = Some(ApplicationBuild {
            source,
            recipe: BuildRecipe(build.clone()),
            builder: builder.to_string(),
            notes: notes.clone(),
        });
        release.commit_dir = Some(dir.clone());
        release.manifests = Some(ManifestRead {
            dir: source_dir.clone(),
            names: detect::MANIFESTS.iter().map(ToString::to_string).collect(),
            max_bytes: MANIFEST_BYTES,
        });
    }
    let config = laravel::config();
    let timeouts = config.section::<Timeouts>();
    Ok(DeployApplication {
        build: build_first,
        registry: deploy.registry.map(sign_in),
        rollout: ApplicationRollout {
            container: spec(container),
            source,
            proxy_network: TRAEFIK_NETWORK.to_string(),
            ready_cap_secs: timeouts.deploy_secs,
            restore_secs: timeouts.restore_secs,
        },
        release,
        routes: routes.map(|routes| RoutePublication {
            networks: routes.network.iter().map(ToString::to_string).collect(),
            dir: format!("{TRAEFIK_HOST_DIR}/dynamic"),
            file: routes.file.clone(),
            config: routes.config.as_ref().map(Secret::new),
            proxy: routes.network.map(|_| proxy::health_check(deploy.server)),
        }),
    })
}

/// Logs how routing went, and runs the full [`routing::sync`] when the host's part was not enough:
/// the proxy needs setting up, or the domains changed while the deployment ran.
async fn finish_routing(
    deploy: &ApplicationDeploy<'_>,
    planned: &ContainerRoutes,
    report: &DeployApplicationReport,
    log: &mut DeployLog,
) {
    let changed = routing::container_routes(deploy.service, deploy.server)
        .await
        .is_ok_and(|now| now.config != planned.config);
    if changed || report.proxy_attention.is_some() {
        if let Some(problem) = &report.proxy_attention {
            log.step(problem.clone()).await;
        }
        match routing::sync(deploy.service, deploy.link, deploy.link).await {
            Ok(notes) => {
                for note in notes {
                    log.step(note).await;
                }
            }
            Err(error) => log.step(format!("Domain routing was not updated: {error}")).await,
        }
        return;
    }
    for warning in &planned.warnings {
        log.step(warning.clone()).await;
    }
    for joined in &report.networks {
        if let Some(error) = &joined.error {
            log.step(format!(
                "The container is not on the {} network yet: {error}",
                joined.network
            ))
            .await;
        }
    }
    match &report.route {
        RouteOutcome::Failed { error } => log.step(format!("Domain routing was not updated: {error}")).await,
        RouteOutcome::Written => {
            if let Some(note) = &planned.routed {
                log.step(note.clone()).await;
            }
        }
        RouteOutcome::Unchanged => {}
    }
}

fn released(plan: &DeployPlan, report: DeployApplicationReport) -> Released {
    if let Some(patches) = plan.patches() {
        patches.keep_seen(report.seen);
    }
    Released {
        image_ref: match plan {
            DeployPlan::Image { .. } => report.image_id,
            _ => Some(report.image),
        },
        commit_sha: report.commit_sha,
        runtime: detect::detect_runtime(&report.manifests).map(str::to_string),
        ..Released::default()
    }
}
