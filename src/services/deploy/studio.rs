//! Where the database studio connects for a database service, resolved from what was deployed.

use host_runner::db_studio::{DbEngine, DbTarget};
use os::docker::query::{ContainerFilter, ContainerStatus};
use os::docker::{ContainerInspect, DockerCli, NetworkInspect};

use super::engine::Engine;
use super::plan::container_name;
use super::secrets::parse_env_pairs;
use super::swarm::stack_name;
use crate::models::Service;
use crate::services::agent::types::TRAEFIK_NETWORK;

/// The bridge through which a host reaches its own Swarm tasks; overlay addresses are not routed to it.
const GATEWAY_NETWORK: &str = "docker_gwbridge";
const SWARM_SERVICE_LABEL: &str = "com.docker.swarm.service.name";

/// The standalone container whose address the target still needs, because no host port leads to it.
/// Until it is resolved with [`container_address`], the target names the container itself.
pub fn studio_container(service: &Service) -> Option<String> {
    (!service.on_swarm() && service.external_port.is_none()).then(|| container_name(service.id))
}

/// The Swarm service whose task address the target still needs, because it publishes no port for it.
/// Until it is resolved with [`swarm_task_address`], the target names the service itself.
pub fn studio_swarm_service(service: &Service) -> Option<String> {
    let engine = Engine::of(service.db_kind.as_deref(), service.image.as_deref()).ok()?;
    (service.on_swarm() && matches!(swarm_published_port(service, engine.port()), Ok(None)))
        .then(|| format!("{}_app", stack_name(service.id as i64)))
}

/// Where this Docker host reaches a running task of `swarm_service` that publishes no port.
pub async fn swarm_task_address(docker: &DockerCli, swarm_service: &str) -> Result<String, String> {
    let containers = docker.containers();
    let tasks = containers
        .ps()
        .filter(ContainerFilter::Status(ContainerStatus::Running))
        .filter(ContainerFilter::label(SWARM_SERVICE_LABEL, swarm_service))
        .list()
        .await
        .map_err(|error| format!("Could not list the database containers: {error}"))?;
    let task = tasks.first().ok_or(
        "No running container of this database was found on its server. Its task is either not running yet or \
         runs on another Swarm node, which only a published port can reach: publish the database port in the \
         service's Swarm settings, or constrain the service to this server's node.",
    )?;
    let inspect = containers
        .inspect(&task.id)
        .await
        .map_err(|error| format!("Could not inspect the database container: {error}"))?;
    // Absent when no task on this host has a gateway, in which case the default bridge may still lead there.
    let gateway = docker.networks().inspect(GATEWAY_NETWORK).await.ok();
    task_address(&inspect, gateway.as_ref())
        .ok_or_else(|| "The database container has no address its server can reach.".to_string())
}

/// A Swarm task's address as its host sees it. Its overlay addresses are deliberately never used.
fn task_address(inspect: &ContainerInspect, gateway: Option<&NetworkInspect>) -> Option<String> {
    let networks = &inspect.network_settings.networks;
    if networks.contains_key("host") {
        return Some("127.0.0.1".into());
    }
    gateway
        .and_then(|gateway| gateway.containers.get(&inspect.id))
        .and_then(|endpoint| endpoint["IPv4Address"].as_str())
        .and_then(|address| address.split('/').next())
        .or_else(|| networks.get("bridge")?["IPAddress"].as_str())
        .filter(|address| !address.is_empty())
        .map(str::to_string)
}

/// The address a container has on its Docker host, preferring the network deployments join.
pub fn container_address(inspect: &ContainerInspect) -> Option<String> {
    let networks = &inspect.network_settings.networks;
    let mut names: Vec<&String> = networks.keys().collect();
    names.sort_by_key(|name| (name.as_str() != TRAEFIK_NETWORK, name.as_str()));
    names
        .into_iter()
        .filter_map(|name| networks[name]["IPAddress"].as_str())
        .chain([inspect.network_settings.ip_address.as_str()])
        .find(|address| !address.is_empty())
        .map(str::to_string)
}

/// The connection a database service accepts from its own host.
pub fn studio_target(service: &Service) -> Result<DbTarget, String> {
    let engine = Engine::of(service.db_kind.as_deref(), service.image.as_deref())?;
    let env = service
        .env_vars_encrypted
        .as_ref()
        .map(|text| parse_env_pairs(text))
        .unwrap_or_default();
    // Variables override the fields at deploy time, so they do here too. References are not values.
    let variable = |name: &str| env.get(name).filter(|value| !value.is_empty() && !value.contains("${"));
    let field = |value: Option<&str>| value.filter(|value| !value.is_empty()).map(str::to_string);
    let setting = |name: &str, value: Option<&str>| variable(name).cloned().or_else(|| field(value));

    let user = service.db_user.as_deref();
    let password = service.db_password_encrypted.as_ref().map(|password| password.as_str());
    let name = service.db_name.as_deref();
    let (engine_kind, user, password, database) = match engine {
        Engine::Postgres => {
            let user = setting("POSTGRES_USER", user).unwrap_or_else(|| "postgres".into());
            let database = setting("POSTGRES_DB", name).unwrap_or_else(|| user.clone());
            (
                DbEngine::Postgres,
                Some(user),
                setting("POSTGRES_PASSWORD", password),
                Some(database),
            )
        }
        Engine::MySql => (
            DbEngine::MySql,
            Some(setting("MYSQL_USER", user).unwrap_or_else(|| "root".into())),
            setting("MYSQL_PASSWORD", password).or_else(|| setting("MYSQL_ROOT_PASSWORD", None)),
            setting("MYSQL_DATABASE", name),
        ),
        Engine::MariaDb => (
            DbEngine::MariaDb,
            Some(setting("MARIADB_USER", user).unwrap_or_else(|| "root".into())),
            setting("MARIADB_PASSWORD", password).or_else(|| setting("MARIADB_ROOT_PASSWORD", None)),
            setting("MARIADB_DATABASE", name),
        ),
        Engine::Mongo => (
            DbEngine::MongoDb,
            Some(setting("MONGO_INITDB_ROOT_USERNAME", user).unwrap_or_else(|| "root".into())),
            setting("MONGO_INITDB_ROOT_PASSWORD", password),
            setting("MONGO_INITDB_DATABASE", name),
        ),
        Engine::Redis => (DbEngine::Redis, None, field(password), None),
        Engine::LibSql => (DbEngine::LibSql, field(user), field(password), None),
    };

    let (host, port) = if let Some(container) = studio_container(service) {
        (container, engine.port())
    } else if let Some(swarm_service) = studio_swarm_service(service) {
        (swarm_service, engine.port())
    } else {
        ("127.0.0.1".into(), published_port(service, engine.port())?)
    };

    Ok(DbTarget {
        engine: engine_kind,
        host,
        port,
        database,
        user,
        password,
    })
}

fn published_port(service: &Service, container: u16) -> Result<u16, String> {
    let port = if service.on_swarm() {
        swarm_published_port(service, container)?
    } else {
        let port = service.external_port.ok_or("The database has no published port.")?;
        u16::try_from(port).ok()
    };
    port.filter(|port| *port > 0)
        .ok_or_else(|| "Invalid service port.".to_string())
}

/// Swarm publishes what the endpoint settings name, and otherwise the database's external port.
fn swarm_published_port(service: &Service, container: u16) -> Result<Option<u16>, String> {
    let settings = service.swarm()?;
    let explicit = settings
        .endpoint_spec
        .iter()
        .flat_map(|endpoint| &endpoint.ports)
        .find(|port| port.target_port == container);
    Ok(match explicit {
        Some(port) => port.published_port,
        None => service.external_port.and_then(|port| u16::try_from(port).ok()),
    })
}
