//! What it takes for one service to use another, worked out without overwriting anything.

use host_runner::db_studio::DbEngine;

use crate::models::{Environment, Server, Service, ServiceKind};
use crate::services::deploy::{container_name, merge_env, named_env_values, studio_target};

const SQLD_GRPC_PORT: u16 = 5001;

pub enum LinkChange {
    /// The service's variables with the new one appended.
    Variables(String),
    /// The primary URL a libSQL replica follows.
    Replica(String),
}

/// The outer error is a failure to read; the inner one is why this link cannot be made.
pub async fn plan_link(
    source: &Service,
    target: &Service,
    env_key: Option<&str>,
) -> laravel::Result<Result<LinkChange, String>> {
    let environments = Environment::query()
        .filter(Environment::project_id.eq(source.project_id))
        .get()
        .await?;
    let production = environments.iter().find(|environment| environment.name == "production");
    let environment_of = |service: &Service| service.environment_id.or(production.map(|environment| environment.id));
    if environment_of(source) != environment_of(target) {
        return Ok(Err("Both services must be in the same environment.".to_string()));
    }
    if source.server_id.is_none() || (source.server_id != target.server_id && !share_overlay(source, target).await?) {
        return Ok(Err(
            "Services on different servers need a published port; add the URL under Environment.".to_string(),
        ));
    }

    if source.kind == ServiceKind::Database {
        let siblings = Service::query()
            .filter(Service::project_id.eq(source.project_id))
            .get()
            .await?;
        return Ok(replica_of(source, target, &siblings));
    }

    let shared = environments
        .iter()
        .find(|environment| Some(environment.id) == environment_of(source))
        .and_then(|environment| environment.env_vars_encrypted.as_ref())
        .map(|vars| vars.as_str());
    let local = source.env_vars_encrypted.as_ref().map(|vars| vars.as_str());
    Ok(variable(env_key, target, shared, local))
}

/// Whether both run as Swarm services of one cluster and joined to the panel's overlay, where each
/// answers to its name from any node.
async fn share_overlay(source: &Service, target: &Service) -> laravel::Result<bool> {
    let attached = |service: &Service| {
        service.on_swarm() && service.swarm().is_ok_and(|settings| !settings.detach_default_network)
    };
    if !attached(source) || !attached(target) {
        return Ok(false);
    }
    let (Some(from), Some(to)) = (source.server_id, target.server_id) else {
        return Ok(false);
    };
    let (Some(from), Some(to)) = (Server::find(from).await?, Server::find(to).await?) else {
        return Ok(false);
    };
    Ok(from.swarm_cluster_id.is_some() && from.swarm_cluster_id == to.swarm_cluster_id)
}

fn replica_of(source: &Service, target: &Service, siblings: &[Service]) -> Result<LinkChange, String> {
    let libsql = |service: &Service| {
        service.kind == ServiceKind::Database
            && studio_target(service).is_ok_and(|connection| connection.engine == DbEngine::LibSql)
    };
    if !libsql(source) || !libsql(target) {
        return Err("A database can only be linked as a libSQL replica of another libSQL database.".to_string());
    }
    if source.sqld_node == "replica" {
        return Err(format!(
            "{} already follows a primary; change it in its settings.",
            source.name
        ));
    }
    if target.sqld_node == "replica" {
        return Err(format!("{} is a replica; link to its primary instead.", target.name));
    }
    let own = format!("//{}:", container_name(source.id));
    if siblings
        .iter()
        .any(|other| other.sqld_primary_url.as_deref().is_some_and(|url| url.contains(&own)))
    {
        return Err(format!("{} is the primary of another replica.", source.name));
    }
    Ok(LinkChange::Replica(format!(
        "http://{}:{SQLD_GRPC_PORT}",
        container_name(target.id)
    )))
}

fn variable(
    env_key: Option<&str>,
    target: &Service,
    shared: Option<&str>,
    local: Option<&str>,
) -> Result<LinkChange, String> {
    let key = env_key.map(str::trim).unwrap_or_default();
    let valid = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err("Use letters, digits and underscores, not starting with a digit.".to_string());
    }
    if named_env_values(&merge_env(shared, local)).contains_key(key) {
        return Err(format!("{key} is already set; pick another name."));
    }
    let line = format!("{key}={}", internal_url(target)?);
    let existing = local.unwrap_or_default().trim_end();
    Ok(LinkChange::Variables(if existing.is_empty() {
        line
    } else {
        format!("{existing}\n{line}")
    }))
}

/// How another container on the same Docker network reaches the target.
fn internal_url(target: &Service) -> Result<String, String> {
    let host = container_name(target.id);
    match target.kind {
        ServiceKind::Compose => Err("A compose stack has several hosts; add the URL under Environment.".to_string()),
        ServiceKind::App if target.port > 0 => Ok(format!("http://{host}:{}", target.port)),
        ServiceKind::App => Err(format!("Set a port on {} first.", target.name)),
        ServiceKind::Database => {
            let connection = studio_target(target)?;
            let (scheme, port) = match connection.engine {
                DbEngine::Postgres => ("postgresql", 5432),
                DbEngine::MySql => ("mysql", 3306),
                DbEngine::MariaDb => ("mariadb", 3306),
                DbEngine::MongoDb => ("mongodb", 27017),
                DbEngine::Redis => ("redis", 6379),
                DbEngine::LibSql => ("http", 8080),
            };
            let encode = |value: &str| urlencoding::encode(value).into_owned();
            let user = connection.user.as_deref().map(encode).unwrap_or_default();
            let auth = match connection.password.as_deref().filter(|password| !password.is_empty()) {
                Some(password) => format!("{user}:{}@", encode(password)),
                None if user.is_empty() || connection.engine == DbEngine::LibSql => String::new(),
                None => format!("{user}@"),
            };
            let database = connection
                .database
                .as_deref()
                .filter(|_| !matches!(connection.engine, DbEngine::LibSql | DbEngine::Redis))
                .map(|name| format!("/{}", encode(name)))
                .unwrap_or_default();
            let options = match connection.engine {
                DbEngine::MongoDb if !auth.is_empty() => "?authSource=admin",
                _ => "",
            };
            Ok(format!("{scheme}://{auth}{host}:{port}{database}{options}"))
        }
    }
}
