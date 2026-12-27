use reqwest::Method;
use serde_json::{Map, Value, json};

use super::{Session, confirm, projects};
use crate::args::{CreateService, ServiceCommand};
use crate::client::{Client, Retry};
use crate::error::{Error, Result};
use crate::output::{self, Column, column};

const COLUMNS: &[Column] = &[
    column("ID", "/id"),
    column("NAME", "/config/name"),
    column("KIND", "/config/kind"),
    column("STATUS", "/runtime/status"),
    column("PROJECT", "/project_id"),
    column("SERVER", "/config/server_id"),
];

pub async fn run(session: &Session, command: ServiceCommand) -> Result<()> {
    let client = &session.client;
    match command {
        ServiceCommand::List {
            project,
            environment,
            server,
            name,
        } => {
            let mut query = Vec::new();
            if let Some(project) = project {
                query.push(("project_id", projects::resolve(client, &project).await?.to_string()));
            }
            query.extend(environment.map(|id| ("environment_id", id.to_string())));
            query.extend(server.map(|id| ("server_id", id.to_string())));
            query.extend(name.map(|name| ("name", name)));
            let services = client.list("/v1/services", &query).await?;
            output::list(session.json, services, COLUMNS);
        }
        ServiceCommand::Get { service } => {
            let id = resolve(client, &service).await?;
            let service = client.get(&format!("/v1/services/{id}"), &[]).await?;
            output::item(session.json, &service);
        }
        ServiceCommand::Create(new) => create(session, *new).await?,
        ServiceCommand::Restart { service } => operate(session, &service, "restart").await?,
        ServiceCommand::Stop { service } => operate(session, &service, "stop").await?,
        ServiceCommand::Delete {
            service,
            remove_volumes,
            confirm: confirmation,
        } => {
            let volumes = if remove_volumes { " and its volumes" } else { "" };
            confirm(confirmation.yes, &format!("delete service `{service}`{volumes}"))?;
            let id = resolve(client, &service).await?;
            let query = [("remove_volumes", remove_volumes.to_string())];
            let answer = client
                .send(
                    Method::DELETE,
                    &format!("/v1/services/{id}"),
                    &query,
                    None,
                    Retry::Never,
                )
                .await?;
            for warning in answer["warnings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                eprintln!("warning: {warning}");
            }
            if session.json {
                output::json(&json!({ "deleted": true, "id": id, "warnings": answer["warnings"] }));
            } else {
                output::line(&format!("Deleted service {id}."));
            }
        }
    }
    Ok(())
}

async fn operate(session: &Session, service: &str, operation: &str) -> Result<()> {
    let id = resolve(&session.client, service).await?;
    let service = session
        .client
        .post(&format!("/v1/services/{id}/{operation}"), None, Retry::Never)
        .await?;
    output::item(session.json, &service);
    Ok(())
}

async fn create(session: &Session, new: CreateService) -> Result<()> {
    let compose = match &new.compose_file {
        Some(path) => Some(
            std::fs::read_to_string(path)
                .map_err(|error| Error::usage(format!("Cannot read {}: {error}", path.display())))?,
        ),
        None => None,
    };
    let project = projects::resolve(&session.client, &new.project).await?;
    let request_id = new.request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    let fields = [
        ("name", json!(new.name)),
        ("kind", json!(new.kind.name())),
        ("environment_id", json!(new.environment)),
        ("server_id", json!(new.server)),
        ("description", json!(new.description)),
        ("image", json!(new.image)),
        ("repo_url", json!(new.repo)),
        ("branch", json!(new.branch)),
        ("port", json!(new.port)),
        ("build_type", json!(new.build_type)),
        ("db_kind", json!(new.db_kind)),
        ("compose_yaml", json!(compose)),
        ("request_id", json!(request_id)),
    ];
    // What was not given is left out, so the panel's defaults apply.
    let body: Map<String, Value> = fields
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    let service = session
        .client
        .post(
            &format!("/v1/projects/{project}/services"),
            Some(&body.into()),
            Retry::Safe,
        )
        .await?;
    output::item(session.json, &service);
    Ok(())
}

/// The id of a service named by id or `project/environment/name`.
pub async fn resolve(client: &Client, reference: &str) -> Result<u64> {
    if let Ok(id) = reference.parse() {
        return Ok(id);
    }
    let parts: Vec<&str> = reference.splitn(3, '/').collect();
    let &[project, environment, name] = parts.as_slice() else {
        return Err(Error::usage("Name a service by id or as project/environment/name."));
    };
    let project = projects::resolve(client, project).await?;
    let environments = client
        .list(&format!("/v1/projects/{project}/environments"), &[])
        .await?;
    let matches = environments
        .iter()
        .filter(|item| item["name"].as_str() == Some(environment));
    let environment = projects::only(matches, "environment", environment)?;
    let query = [("environment_id", environment.to_string()), ("name", name.to_string())];
    let services = client.list("/v1/services", &query).await?;
    projects::only(services.iter(), "service", reference)
}
