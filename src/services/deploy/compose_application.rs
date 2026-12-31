//! A compose project deployed by its host in one task, from the snapshot of what was up to its
//! routes.

use host_tasks::{DeployCompose, DeployComposeReport, PreviousPatches};

use super::application::ApplicationDeploy;
use super::compose_restore::{Access, abandon_compose};
use super::execute::{compose_release, sign_in};
use super::patches::PlannedPatch;
use super::plan::{ComposePlan, ComposeSource, DeployPlan, Released};
use super::rollout_task;
use crate::config::timeouts::Timeouts;
use crate::jobs::deploy_log::DeployLog;
use crate::services::routing::{self, PlannedRoutes};
use crate::services::server::tasks;

/// Deploys and routes a compose project in one call. `None` when the plan is of another kind or
/// the host cannot take the task, with nothing started.
pub(crate) async fn deploy_compose(
    deploy: &ApplicationDeploy<'_>,
    log: &mut DeployLog,
) -> Result<Option<Released>, String> {
    let DeployPlan::Compose(compose) = deploy.plan else {
        return Ok(None);
    };
    // A stack is left to Swarm. Asked before anything is prepared for the task.
    if compose.stack || !tasks::takes_tasks(deploy.link).await {
        return Ok(None);
    }
    let access = Access {
        link: deploy.link,
        executor: deploy.executor,
        auth: deploy.auth,
        swap: deploy.swap,
    };
    let routes = match routing::plan_routes(deploy.service, deploy.server, true).await {
        Ok(routes) => routes,
        Err(error) => {
            log.step(format!("Domain routing was not updated: {error}")).await;
            None
        }
    };
    let task = DeployCompose {
        registry: deploy.registry.map(sign_in),
        release: compose_release(compose, &access),
        project: compose.project.clone(),
        previous_patches: PreviousPatches {
            clear: compose
                .patches
                .owned()
                .iter()
                .map(|path| path.as_str().to_string())
                .collect(),
            reapply: compose.previous_patches.iter().map(PlannedPatch::to_file).collect(),
        },
        custom: compose.command.clone(),
        pull: compose.pull,
        ready_cap_secs: laravel::config().section::<Timeouts>().deploy_secs,
        routes: routes.as_ref().map(|routes| routes.plan.clone()),
    };
    match rollout_task::on_linked_host(deploy.link, task, deploy.swap, log).await {
        Ok(None) => Ok(None),
        Ok(Some(report)) => {
            deploy.swap.forget_keys();
            deploy.swap.set_compose(None);
            finish_routing(deploy, routes.as_ref(), &report, log).await;
            Ok(Some(released(compose, report)))
        }
        Err(error) => {
            // The task restores what it can itself; this is for one that was cut off.
            match abandon_compose(compose, &access, log).await {
                Ok(Some(done)) => log.step(done).await,
                Ok(None) => {}
                Err(undo) => log.step(format!("Could not undo the compose deployment: {undo}")).await,
            }
            deploy.swap.set_compose(None);
            // Restored compose containers are new ones, which have to rejoin the proxy network.
            sync(deploy, log).await;
            Err(error)
        }
    }
}

/// Logs how routing went, and runs the full [`routing::sync`] when the host's part was not enough:
/// the proxy or a domain needs attention, or the domains changed while the deployment ran.
async fn finish_routing(
    deploy: &ApplicationDeploy<'_>,
    planned: Option<&PlannedRoutes>,
    report: &DeployComposeReport,
    log: &mut DeployLog,
) {
    let (Some(planned), Some(routes)) = (planned, &report.routes) else {
        return sync(deploy, log).await;
    };
    let unchanged = routing::plan_routes(deploy.service, deploy.server, true)
        .await
        .is_ok_and(|now| now.is_some_and(|now| now.plan == planned.plan));
    match routes {
        Ok(published) => match planned.notes(published).filter(|_| unchanged) {
            Some(notes) => {
                for note in notes {
                    log.step(note).await;
                }
            }
            None => sync(deploy, log).await,
        },
        Err(error) => log.step(format!("Domain routing was not updated: {error}")).await,
    }
}

async fn sync(deploy: &ApplicationDeploy<'_>, log: &mut DeployLog) {
    match routing::sync(deploy.service, deploy.link, deploy.link).await {
        Ok(notes) => {
            for note in notes {
                log.step(note).await;
            }
        }
        Err(error) => log.step(format!("Domain routing was not updated: {error}")).await,
    }
}

fn released(compose: &ComposePlan, report: DeployComposeReport) -> Released {
    compose.patches.keep_seen(report.seen);
    Released {
        compose_snapshot: match &compose.source {
            ComposeSource::Raw { yaml } => Some(yaml.clone()),
            ComposeSource::Git { .. } => None,
        },
        commit_sha: report.commit_sha,
        ..Released::default()
    }
}
