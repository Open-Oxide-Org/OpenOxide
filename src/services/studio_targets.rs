//! The databases a compose stack runs, or an application is wired to, for the studio.
//! Credentials are only read on the server; nothing here that is serialized holds one.

use std::collections::BTreeMap;

use host_runner::db_studio::DbEngine;
pub use host_runner::db_studio::discover::{container_target, image_engine};
use serde::Serialize;

use crate::models::{Environment, Project, Server, Service, ServiceKind};
use crate::services::deploy::{merge_env, named_env_values, studio_target};
use crate::services::topology;

/// One database the studio of a compose stack or an application can open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StudioTarget {
    /// The compose service's name, or the linked database service's id.
    pub key: String,
    pub name: String,
    pub engine: DbEngine,
    pub image: Option<String>,
    /// The database service behind an application's link.
    pub database_service_id: Option<u64>,
}

/// A database service an application's variables point at.
pub struct LinkedDatabase {
    pub target: StudioTarget,
    pub service: Service,
    /// The database the application itself names, when its variable carries one.
    pub database: Option<String>,
}

/// `${VAR}`, `${VAR:-default}` and `$VAR` as compose fills them in.
fn interpolate(text: &str, env: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let (name, default, used) = match after.strip_prefix('{').and_then(|inner| inner.split_once('}')) {
            Some((inner, _)) => {
                let (name, default) = match inner.split_once(":-").or_else(|| inner.split_once('-')) {
                    Some((name, default)) => (name, default),
                    None => (inner.split(':').next().unwrap_or(inner), ""),
                };
                (name, default, inner.len() + 2)
            }
            None => {
                let length = after
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(after.len());
                (&after[..length], "", length)
            }
        };
        match env.get(name).filter(|value| !value.is_empty()) {
            Some(value) => out.push_str(value),
            None => out.push_str(default),
        }
        rest = &after[used..];
    }
    out.push_str(rest);
    out
}

/// The compose file the panel itself holds; `None` when the stack reads it from its repository.
pub fn pasted_compose(service: &Service) -> Option<&str> {
    let filled = |value: &Option<String>| value.as_deref().is_some_and(|value| !value.trim().is_empty());
    if filled(&service.repo_url) && service.source_type.as_deref() != Some("RAW") {
        return None;
    }
    service.compose_yaml.as_deref().filter(|yaml| !yaml.trim().is_empty())
}

/// The database services a compose file declares, in the order it declares them.
pub fn compose_targets(yaml: &str, env_text: &str) -> Vec<StudioTarget> {
    let Ok(mut document) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml) else {
        return Vec::new();
    };
    // An unresolvable merge key leaves the rest of the file readable.
    let _ = document.apply_merge();
    let Some(services) = document.get("services").and_then(|services| services.as_mapping()) else {
        return Vec::new();
    };
    let env = named_env_values(env_text);
    services
        .iter()
        .filter_map(|(name, service)| {
            let name = name.as_str()?;
            let image = interpolate(service.get("image")?.as_str()?, &env);
            Some(compose_target(name, image_engine(&image)?, image))
        })
        .collect()
}

pub fn compose_target(name: &str, engine: DbEngine, image: String) -> StudioTarget {
    StudioTarget {
        key: name.to_string(),
        name: name.to_string(),
        engine,
        image: Some(image),
        database_service_id: None,
    }
}

/// The database name of a connection URL's path, or of the variable that conventionally goes beside a host.
fn linked_database_name(env: &BTreeMap<String, String>, key: &str) -> Option<String> {
    if let Some((_, rest)) = env.get(key).and_then(|value| value.split_once("://")) {
        let path = rest.split_once('/').map(|(_, path)| path).unwrap_or_default();
        let name = path.split(['?', '#', '/']).next().unwrap_or_default();
        return (!name.is_empty()).then(|| name.to_string());
    }
    let prefix = ["HOSTNAME", "HOST", "ADDRESS", "ADDR", "SERVER"]
        .iter()
        .find_map(|suffix| key.strip_suffix(suffix))?;
    ["DATABASE", "NAME", "DB"]
        .iter()
        .find_map(|suffix| env.get(&format!("{prefix}{suffix}")))
        .filter(|name| !name.is_empty())
        .cloned()
}

/// The database services of the application's own project that its variables point at. A connection
/// string is never dialled: it only selects a database service the panel already manages.
pub async fn linked_databases(
    application: &Service,
    project: &Project,
    environments: &[Environment],
    servers: &[Server],
) -> laravel::Result<Vec<LinkedDatabase>> {
    if application.kind != ServiceKind::App {
        return Ok(Vec::new());
    }
    let siblings = project.services().get().await?;
    let edges = topology::project_edges(&siblings, servers, environments).await?;
    let production = environments.iter().find(|environment| environment.name == "production");
    let environment_id = application
        .environment_id
        .or(production.map(|environment| environment.id));
    let env = named_env_values(&merge_env(
        environments
            .iter()
            .find(|environment| Some(environment.id) == environment_id)
            .and_then(|environment| environment.env_vars_encrypted.as_ref())
            .map(|vars| vars.as_str()),
        application.env_vars_encrypted.as_ref().map(|vars| vars.as_str()),
    ));

    let mut linked: Vec<LinkedDatabase> = Vec::new();
    for edge in edges
        .into_iter()
        .filter(|edge| edge.source_service_id == application.id)
    {
        let Some(service) = siblings
            .iter()
            .find(|service| service.id == edge.target_service_id && service.kind == ServiceKind::Database)
        else {
            continue;
        };
        let Ok(connection) = studio_target(service) else {
            continue;
        };
        let database = linked_database_name(&env, &edge.env_key);
        match linked.iter_mut().find(|link| link.service.id == service.id) {
            Some(link) => link.database = link.database.take().or(database),
            None => linked.push(LinkedDatabase {
                target: StudioTarget {
                    key: service.id.to_string(),
                    name: service.name.clone(),
                    engine: connection.engine,
                    image: service.image.clone(),
                    database_service_id: Some(service.id),
                },
                service: service.clone(),
                database,
            }),
        }
    }
    Ok(linked)
}
