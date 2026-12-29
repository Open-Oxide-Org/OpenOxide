use std::collections::HashMap;

use laravel::auth::Authenticated;
use laravel::http::Query;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde::Serialize;

use crate::http::dto::projects::ServiceSummary;
use crate::http::handlers::{deployments, servers};
use crate::models::{
    DeployMode, Deployment, DeploymentStatus, Environment, MetricRange, Project, Server, ServerStatus, Service,
    ServiceDomain, User, Workspace,
};
use crate::services::agent::{self as agent_service, AgentRegistry, history};

const RECENT_DEPLOYMENTS: u64 = 20;
/// The span of the deployment activity chart.
const ACTIVITY_SECONDS: u64 = 14 * 24 * 3600;
/// A container reading older than this no longer describes the service.
const STATS_FRESH_SECONDS: u64 = 300;
/// One reading a minute for the last hour.
const HISTORY_POINTS: u64 = 60;

#[derive(Serialize)]
struct OverviewProject {
    id: u64,
    name: String,
}

#[derive(Serialize)]
struct OverviewService {
    #[serde(flatten)]
    summary: ServiceSummary,
    project_id: u64,
    /// Where its containers are watched.
    server_id: Option<u64>,
    deploy_mode: DeployMode,
    compose_type: Option<String>,
    domain: Option<OverviewDomain>,
    /// The latest reading, absent once it has gone stale.
    cpu_percent: Option<f64>,
    mem_used: Option<i64>,
}

#[derive(Serialize)]
struct OverviewDomain {
    host: String,
    https: bool,
}

/// Which server's last hour the page charts.
#[laravel::query]
pub struct OverviewQuery {
    pub server: Option<u64>,
}

/// The active workspace at a glance. It only reads: the Servers page is what registers the local host.
#[laravel::auth::page(home)]
pub async fn show(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    Query(query): Query<OverviewQuery>,
) -> laravel::Result<Page> {
    let scope = Workspace::active(&user).await?.scope();
    let (servers, projects) = tokio::try_join!(
        Server::query()
            .filter(crate::workspace_servers!(scope))
            .order_by(Server::name.asc())
            .get(),
        Project::query()
            .filter(crate::in_workspace!(Project, scope))
            .order_by(Project::name.asc())
            .get(),
    )?;
    let project_ids: Vec<u64> = projects.iter().map(|project| project.id).collect();
    let since = agent_service::seconds_ago(ACTIVITY_SECONDS);
    // Only the start times are read; the page groups them into the viewer's own days.
    let started = async |status: Option<DeploymentStatus>| {
        let mut query = deployments::owned_by(&user)
            .await?
            .filter(Deployment::created_at.gt(since));
        if let Some(status) = status {
            query = query.filter(Deployment::status.eq(status));
        }
        query.pluck(Deployment::created_at).await
    };

    let (services, environments, recent, all, succeeded, failed) = tokio::try_join!(
        Service::query()
            .filter(Service::project_id.is_in(&project_ids))
            .order_by(Service::name.asc())
            .get(),
        Environment::query()
            .filter(Environment::project_id.is_in(&project_ids))
            .count(),
        async {
            deployments::owned_by(&user)
                .await?
                .with(Deployment::service)
                .order_by(Deployment::id.desc())
                .limit(RECENT_DEPLOYMENTS)
                .get()
                .await
        },
        started(None),
        started(Some(DeploymentStatus::Succeeded)),
        started(Some(DeploymentStatus::Failed)),
    )?;

    let server_statuses: HashMap<u64, ServerStatus> = servers.iter().map(|s| (s.id, s.status)).collect();
    // Only one of the workspace's own servers is ever charted, whatever the query asks for.
    let charted = servers
        .iter()
        .find(|server| Some(server.id) == query.server)
        .or_else(|| servers.iter().find(|server| server.status == ServerStatus::Online))
        .or_else(|| servers.first());
    let (selected, history) = match charted {
        Some(server) => {
            let history = history::server_history(&registry, server, Some(MetricRange::Hour), HISTORY_POINTS).await?;
            (Some(server.id), history.samples)
        }
        None => (None, Vec::new()),
    };

    let service_ids: Vec<u64> = services.iter().map(|service| service.id).collect();
    let mut domains: HashMap<u64, OverviewDomain> = HashMap::new();
    for domain in ServiceDomain::query()
        .filter(ServiceDomain::service_id.is_in(&service_ids))
        .order_by(ServiceDomain::id.asc())
        .get()
        .await?
    {
        domains.entry(domain.service_id).or_insert(OverviewDomain {
            host: domain.host,
            https: domain.https,
        });
    }
    let fresh = agent_service::seconds_ago(STATS_FRESH_SECONDS);
    let servers = servers::with_latest_metrics(&registry, servers).await?;

    Ok(inertia::render(
        "Overview",
        props! {
            servers => servers,
            projects => projects
                .into_iter()
                .map(|project| OverviewProject { id: project.id, name: project.name })
                .collect::<Vec<_>>(),
            services => services
                .into_iter()
                .map(|service| {
                    let project_id = service.project_id;
                    let server_status = service.server_id.and_then(|id| server_statuses.get(&id).copied());
                    let domain = domains.remove(&service.id).or_else(|| {
                        let host = service.domain.clone().filter(|host| !host.is_empty())?;
                        Some(OverviewDomain { host, https: false })
                    });
                    let current = service.stats_at.is_some_and(|at| at > fresh);
                    OverviewService {
                        project_id,
                        server_id: service.server_id,
                        deploy_mode: service.deploy_mode,
                        compose_type: service.compose_type.clone(),
                        domain,
                        cpu_percent: service.stats_cpu_percent.filter(|_| current),
                        mem_used: service.stats_mem_used.filter(|_| current),
                        summary: ServiceSummary::new(service, server_status),
                    }
                })
                .collect::<Vec<_>>(),
            environmentCount => environments,
            selectedServer => selected,
            history => history,
            deployments => recent,
            activity => props! { all => all, succeeded => succeeded, failed => failed },
        },
    ))
}
