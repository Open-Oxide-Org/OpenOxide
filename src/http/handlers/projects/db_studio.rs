//! Browsing and querying a database's data, through the agent on its server.

use std::time::Duration;

use host_runner::db_studio::{self, DbTarget, Limits, StudioError, StudioQueryRequest, StudioQueryResult, wire};
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::docker::DockerCli;
use os::docker::query::ContainerFilter;

use crate::events::AuditRecorded;
use crate::http::dto::db_studio::{ConnectedVia, StudioQuery, StudioSchema, StudioSchemaQuery};
use crate::http::dto::errors::ApiError;
use crate::models::{Server, Service, ServiceKind, ServicePolicy, ServiceStatus, User};
use crate::services::agent::AgentRegistry;
use crate::services::deploy::swarm::task_location::{LocationError, runs_tasks, task_location};
use crate::services::deploy::{
    container_address, studio_container, studio_swarm_service, studio_target, swarm_task_address,
};
use crate::services::server::executor::ServerExecutor;
use crate::services::studio::targets::{
    LinkedDatabase, StudioTarget, compose_target, compose_targets, container_target, image_engine, linked_databases,
    pasted_compose,
};

/// Allowed on top of the query's own deadline for the trip to the agent and back.
const RPC_GRACE: Duration = Duration::from_secs(5);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(10);
const COMPOSE_PROJECT_LABEL: &str = "com.docker.compose.project";
const COMPOSE_SERVICE_LABEL: &str = "com.docker.compose.service";
const STACK_LABEL: &str = "com.docker.stack.namespace";
const SWARM_SERVICE_LABEL: &str = "com.docker.swarm.service.name";

pub async fn schema(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<StudioSchemaQuery>,
) -> laravel::Result<Json<StudioSchema>> {
    let database = query.database.clone();
    let key = query.target.clone();
    let request = query.into_request();
    let Connection {
        service,
        server,
        source,
    } = connection(&user, service.id, key.as_deref()).await?;
    let agent = agent(&server).await?;
    let target = resolve(&service, &server, source, database.as_deref()).await?;
    let (page, connected_via) = match agent {
        Some(mut client) => {
            let message = wire::schema_request(&target, &request);
            let limits = Limits::new(request.limit, None);
            let response = tokio::time::timeout(limits.timeout + RPC_GRACE, client.db_studio(message))
                .await
                .map_err(|_| agent_silent())?
                .map_err(|status| failure(wire::error_from_status(&status)))?;
            let page = wire::schema_page(target.engine, response.into_inner()).map_err(failure)?;
            (page, ConnectedVia::Agent)
        }
        None => (
            db_studio::schema(&target, &request).await.map_err(failure)?,
            ConnectedVia::Direct,
        ),
    };

    Ok(Json(StudioSchema { page, connected_via }))
}

pub async fn query(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<StudioQuery>,
) -> laravel::Result<Json<StudioQueryResult>> {
    let mut session = Session::open(&user, service.id, form.target.as_deref(), form.database.as_deref()).await?;
    let request = form.into_request();
    if !request.read_only {
        session.record_write(&user).await;
    }
    Ok(Json(session.run(&request).await?))
}

/// One resolved database, ready to run statements on.
pub(super) struct Session {
    service: Service,
    agent: Option<agent_grpc::client::Client>,
    pub(super) target: DbTarget,
}

impl Session {
    pub(super) async fn open(
        user: &User,
        service_id: u64,
        key: Option<&str>,
        database: Option<&str>,
    ) -> laravel::Result<Self> {
        let Connection {
            service,
            server,
            source,
        } = connection(user, service_id, key).await?;
        let agent = agent(&server).await?;
        let target = resolve(&service, &server, source, database).await?;
        Ok(Self { service, agent, target })
    }

    /// Recorded before the statement runs: a write can take effect and still fail to report back.
    pub(super) async fn record_write(&self, user: &User) {
        AuditRecorded::emit(
            user,
            "service.database_written",
            "deployments",
            "service",
            Some(&self.service.name),
            None,
        )
        .await;
    }

    pub(super) async fn run(&mut self, request: &StudioQueryRequest) -> laravel::Result<StudioQueryResult> {
        let Some(client) = self.agent.as_mut() else {
            return db_studio::query(&self.target, request).await.map_err(failure);
        };
        let message = wire::query_request(&self.target, request);
        let limits = Limits::new(request.limit, request.timeout_secs);
        let response = tokio::time::timeout(limits.timeout + RPC_GRACE, client.db_studio(message))
            .await
            .map_err(|_| agent_silent())?
            .map_err(|status| failure(wire::error_from_status(&status)))?;
        wire::query_result(self.target.engine, response.into_inner()).map_err(failure)
    }
}

/// The databases of a stack whose compose file the panel does not hold, read from its containers.
pub async fn targets(
    Authenticated(user): Authenticated<User>,
    service: Service,
) -> laravel::Result<Json<Vec<StudioTarget>>> {
    let service = load(&user, service.id).await?;
    if service.kind != ServiceKind::Compose {
        return Err(not_a_database());
    }
    let server = server_of(&service)?;
    let docker = docker(&server)?;
    let namespace = service.id.to_string();
    let (project_label, service_label) = if is_stack(&service) {
        (STACK_LABEL, SWARM_SERVICE_LABEL)
    } else {
        (COMPOSE_PROJECT_LABEL, COMPOSE_SERVICE_LABEL)
    };
    let containers = docker
        .containers()
        .ps()
        .all()
        .filter(ContainerFilter::label(project_label, &namespace))
        .list()
        .await
        .map_err(|error| unreachable(format!("Could not list the stack's containers: {error}")))?;
    let mut found: Vec<StudioTarget> = Vec::new();
    for container in containers {
        let name = container
            .labels
            .split(',')
            .filter_map(|label| label.split_once('='))
            .find(|(key, _)| *key == service_label)
            .map(|(_, value)| value.trim_start_matches(&format!("{namespace}_")).to_string());
        if let (Some(name), Some(engine)) = (name, image_engine(&container.image))
            && !found.iter().any(|target| target.key == name)
        {
            found.push(compose_target(&name, engine, container.image));
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(found))
}

/// The database a studio request is about, once the user may use it.
struct Connection {
    /// The service whose page the studio is on.
    service: Service,
    /// Where the database runs.
    server: Server,
    source: Source,
}

enum Source {
    /// A database service, and the database an application linked to it names.
    Service {
        service: Box<Service>,
        target: DbTarget,
        database: Option<String>,
    },
    /// A database container of the compose stack.
    Container { name: String },
}

async fn load(user: &User, service_id: u64) -> laravel::Result<Service> {
    let service = Service::query()
        .with((Service::project, Service::server))
        .find_or_fail(service_id)
        .await?;
    // The studio reads with the database's own credentials, so viewing is not enough.
    user.authorize(ServicePolicy::update, &service).await?;
    Ok(service)
}

fn server_of(service: &Service) -> laravel::Result<Server> {
    service
        .server
        .try_loaded()
        .and_then(|server| server.clone())
        .ok_or_else(|| {
            ApiError::response(
                StatusCode::CONFLICT,
                "host_unavailable",
                "Service has no server assigned.",
            )
        })
}

fn not_a_database() -> laravel::Error {
    ApiError::response(
        StatusCode::UNPROCESSABLE_ENTITY,
        "not_a_database",
        "This service has no database to open.",
    )
}

async fn connection(user: &User, service_id: u64, key: Option<&str>) -> laravel::Result<Connection> {
    let service = load(user, service_id).await?;
    let key = key.filter(|key| !key.is_empty());
    match service.kind {
        ServiceKind::Database => {
            let server = server_of(&service)?;
            let source = database_source(service.clone(), None)?;
            let server = node_of(&service, server, None).await?;
            Ok(Connection {
                service,
                server,
                source,
            })
        }
        ServiceKind::App => {
            let link = linked(&service, key).await?;
            // The application's editor does not get the database's credentials through the link.
            let database = load(user, link.service.id).await?;
            let server = server_of(&database)?;
            let source = database_source(database.clone(), link.database)?;
            let server = node_of(&database, server, None).await?;
            Ok(Connection {
                service,
                server,
                source,
            })
        }
        ServiceKind::Compose => {
            let server = server_of(&service)?;
            let env = service.env_vars_encrypted.as_ref().map(|vars| vars.as_str());
            let name = match pasted_compose(&service) {
                Some(yaml) => compose_targets(yaml, env.unwrap_or_default())
                    .into_iter()
                    .map(|target| target.key)
                    .find(|name| key.is_none_or(|key| key == name)),
                // A repository's compose file: the container lookup is what confirms the name.
                None => key.map(str::to_string),
            }
            .ok_or_else(not_a_database)?;
            let server = node_of(&service, server, Some(&name)).await?;
            Ok(Connection {
                service,
                server,
                source: Source::Container { name },
            })
        }
    }
}

/// The server whose Docker holds the database. A Swarm task may run on any node of the cluster,
/// whatever server its service names.
async fn node_of(service: &Service, server: Server, component: Option<&str>) -> laravel::Result<Server> {
    if !runs_tasks(service) {
        return Ok(server);
    }
    match task_location(service, &server, component, None).await {
        Ok(location) => Ok(location.server),
        Err(LocationError::NotRunning) => Err(ApiError::response(
            StatusCode::CONFLICT,
            "container_not_running",
            "The database has no running task. Start it to browse its data.",
        )),
        Err(LocationError::Unregistered(node)) => Err(ApiError::response(
            StatusCode::CONFLICT,
            "node_not_registered",
            format!("The database runs on Swarm node {node}, which is not a server of this panel. Add that server."),
        )),
        Err(LocationError::Unavailable(error) | LocationError::Remote(error)) => Err(unreachable(error)),
    }
}

async fn linked(application: &Service, key: Option<&str>) -> laravel::Result<LinkedDatabase> {
    let project = application.project.try_loaded().cloned().ok_or_else(not_a_database)?;
    let environments = project.environments().get().await?;
    let server_ids: Vec<u64> = project
        .services()
        .get()
        .await?
        .iter()
        .filter_map(|service| service.server_id)
        .collect();
    let servers = Server::query().filter(Server::id.is_in(server_ids)).get().await?;
    linked_databases(application, &project, &environments, &servers)
        .await?
        .into_iter()
        .find(|link| key.is_none_or(|key| key == link.target.key))
        .ok_or_else(not_a_database)
}

fn database_source(service: Service, database: Option<String>) -> laravel::Result<Source> {
    if service.status != ServiceStatus::Running {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "service_not_running",
            "Start the service to browse its data.",
        ));
    }
    let target = studio_target(&service)
        .map_err(|error| ApiError::response(StatusCode::CONFLICT, "database_unavailable", error))?;
    Ok(Source::Service {
        service: Box::new(service),
        target,
        database,
    })
}

/// The connection itself, pointed at the container as the server's Docker sees it now.
async fn resolve(
    service: &Service,
    server: &Server,
    source: Source,
    selected: Option<&str>,
) -> laravel::Result<DbTarget> {
    let mut target = match source {
        Source::Service {
            service,
            mut target,
            database,
        } => {
            // A name the application carries is a preference; one the engine cannot switch to is ignored.
            let _ = target.select_database(database.as_deref());
            target.select_database(selected).map_err(failure)?;
            locate(&service, server, &mut target).await?;
            return Ok(target);
        }
        Source::Container { name } => compose_connection(service, server, &name).await?,
    };
    target.select_database(selected).map_err(failure)?;
    Ok(target)
}

async fn compose_connection(service: &Service, server: &Server, name: &str) -> laravel::Result<DbTarget> {
    let docker = docker(server)?;
    let stack = is_stack(service);
    let project = service.id.to_string();
    let containers = docker.containers();
    let query = containers.ps().all();
    let query = if stack {
        query.filter(ContainerFilter::label(SWARM_SERVICE_LABEL, format!("{project}_{name}")))
    } else {
        query
            .filter(ContainerFilter::label(COMPOSE_PROJECT_LABEL, &project))
            .filter(ContainerFilter::label(COMPOSE_SERVICE_LABEL, name))
    };
    let found = query
        .list()
        .await
        .map_err(|error| unreachable(format!("Could not list the stack's containers: {error}")))?;
    let Some(container) = found.iter().find(|container| container.state == "running") else {
        let state = found
            .first()
            .map_or("not created", |container| container.state.as_str());
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "container_not_running",
            format!("The {name} container is {state}. Start the stack to browse its data."),
        ));
    };
    let inspect = containers
        .inspect(&container.id)
        .await
        .map_err(|error| unreachable(format!("Could not inspect the database container: {error}")))?;
    let engine = image_engine(&inspect.config.image)
        .or_else(|| image_engine(&container.image))
        .ok_or_else(not_a_database)?;
    let mut target = container_target(engine, &inspect);
    target.host = if stack {
        swarm_task_address(&docker, &format!("{project}_{name}"))
            .await
            .map_err(unreachable)?
    } else if inspect.network_settings.networks.contains_key("host") {
        "127.0.0.1".into()
    } else {
        container_address(&inspect)
            .ok_or_else(|| unreachable("The database container has no network address.".into()))?
    };
    Ok(target)
}

fn is_stack(service: &Service) -> bool {
    service
        .compose_type
        .as_deref()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("stack"))
}

fn unreachable(reason: String) -> laravel::Error {
    failure(StudioError::Unreachable(reason))
}

fn docker(server: &Server) -> laravel::Result<DockerCli> {
    Ok(ServerExecutor::new(server)
        .map_err(unreachable)?
        .docker(INSPECT_TIMEOUT))
}

/// Points a target without a published port at its container, as the server's Docker sees it now.
async fn locate(service: &Service, server: &Server, target: &mut DbTarget) -> laravel::Result<()> {
    let container = studio_container(service);
    let swarm_service = studio_swarm_service(service);
    if container.is_none() && swarm_service.is_none() {
        return Ok(());
    }
    let docker = docker(server)?;
    if let Some(swarm_service) = swarm_service {
        target.host = swarm_task_address(&docker, &swarm_service).await.map_err(unreachable)?;
    } else if let Some(container) = container {
        let inspect = docker
            .containers()
            .inspect(&container)
            .await
            .map_err(|error| unreachable(format!("Could not inspect the database container: {error}")))?;
        target.host = container_address(&inspect)
            .ok_or_else(|| unreachable("The database container has no network address.".into()))?;
    }
    Ok(())
}

/// The live agent link, or `None` when the panel may connect by itself because the database is on its host.
async fn agent(server: &Server) -> laravel::Result<Option<agent_grpc::client::Client>> {
    let client = laravel::resolve::<AgentRegistry>().await?.grpc_client(server.id);
    if client.is_none() && server.is_local != Some(true) {
        return Err(ApiError::response(
            StatusCode::SERVICE_UNAVAILABLE,
            "agent_offline",
            "The server's agent is not connected.",
        ));
    }
    Ok(client)
}

fn agent_silent() -> laravel::Error {
    ApiError::response(
        StatusCode::GATEWAY_TIMEOUT,
        "query_timeout",
        "The agent did not answer in time.",
    )
}

fn failure(error: StudioError) -> laravel::Error {
    let (status, code) = match error {
        StudioError::ReadOnly(_) => (StatusCode::FORBIDDEN, "read_only"),
        StudioError::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, "query_failed"),
        StudioError::Timeout(_) => (StatusCode::GATEWAY_TIMEOUT, "query_timeout"),
        StudioError::Unreachable(_) => (StatusCode::SERVICE_UNAVAILABLE, "database_unreachable"),
    };
    ApiError::response(status, code, error.message())
}
