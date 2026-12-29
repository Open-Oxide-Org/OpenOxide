//! Tools that change a service or its backups.

use laravel::validation::Validate;
use serde_json::{Value, json};

use super::{Caller, Refusal};
use crate::actions;
use crate::actions::services::DeleteMode;
use crate::actions::services::NewService;
use crate::http::dto::mcp::{
    AddDomainInput, BackupInput, CreateImageServiceInput, DeleteServiceInput, ScaleServiceInput, SetVariablesInput,
};
use crate::http::dto::services::{SaveServiceDomain, StoreService};
use crate::http::handlers::projects::service_scalings;
use crate::models::{ServiceBackup, ServiceKind, ServicePolicy};
use crate::services::deploy::named_env_values;
use crate::services::dns::Dns;

fn refused(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal::Failed {
        code,
        message: message.into(),
    }
}

/// Builds a web form from tool arguments and applies the same rules the web request would.
async fn form<T: serde::de::DeserializeOwned + Validate + Sync>(fields: Value) -> Result<T, Refusal> {
    let form: T = serde_json::from_value(fields).map_err(|error| Refusal::Arguments(error.to_string()))?;
    form.validate().await.map_err(laravel::Error::from)?;
    Ok(form)
}

pub(super) async fn set_service_variables(caller: &Caller<'_>, input: SetVariablesInput) -> Result<Value, Refusal> {
    let service = caller.service(input.service_id, ServicePolicy::update).await?;
    let service = actions::services::variables::patch(caller.user, service.id, &input.variables)
        .await
        .map_err(|error| match error.status().is_client_error() {
            // The messages can quote what was sent, and values are secrets.
            true => refused(
                "invalid_variables",
                "The variables were refused. Check the names and any vault references.",
            ),
            false => error.into(),
        })?;
    let names: Vec<String> = named_env_values(&actions::services::variables::read(&service))
        .into_keys()
        .collect();

    Ok(json!({ "service_id": service.id, "env_names": names }))
}

pub(super) async fn add_domain(caller: &Caller<'_>, input: AddDomainInput) -> Result<Value, Refusal> {
    let service = caller.service(input.service_id, ServicePolicy::update).await?;
    let mut fields = json!({
        "host": input.host,
        "https": input.https.unwrap_or(false),
        "service_name": input.service_name,
    });
    if let Some(path) = input.path {
        fields["path"] = json!(path);
    }
    if let Some(port) = input.port {
        fields["port"] = json!(port);
    }
    let form: SaveServiceDomain = form(fields).await?;
    let gateway = laravel::resolve::<Dns>().await?;
    let domain = actions::domains::create(caller.user, &service, &gateway, &form)
        .await?
        .domain;

    Ok(json!({
        "domain_id": domain.id,
        "service_id": service.id,
        "host": domain.host,
        "path": domain.path,
        "port": domain.port,
        "https": domain.https,
    }))
}

pub(super) async fn create_service_from_image(
    caller: &Caller<'_>,
    input: CreateImageServiceInput,
) -> Result<Value, Refusal> {
    let project = caller.project(input.project_id).await?;
    // The action accepts any server the user owns, from whichever workspace.
    if let Some(id) = input.server_id {
        caller.server(id).await?;
    }
    if input.image.trim().is_empty() {
        return Err(refused("invalid_request", "Name the Docker image to run."));
    }
    let mut fields = json!({
        "name": input.name,
        "kind": ServiceKind::App,
        "image": input.image.trim(),
        "server_id": input.server_id,
        "environment_id": input.environment_id,
    });
    if let Some(port) = input.port {
        fields["port"] = json!(port);
    }
    let new = NewService {
        definition: form::<StoreService>(fields).await?,
        settings: None,
        request_id: input.request_id,
    };
    let service = actions::services::create(caller.user, &project, new).await?;

    Ok(json!({ "service_id": service.id, "name": service.name, "status": service.status }))
}

pub(super) async fn scale_service(caller: &Caller<'_>, input: ScaleServiceInput) -> Result<Value, Refusal> {
    // Scaling to none is a stop, which needs the `dangerous` scope.
    if input.replicas == 0 {
        return Err(refused("invalid_request", "Use stop_service to stop a service."));
    }
    let service = caller.service(input.service_id, ServicePolicy::update).await?;
    let converged = service_scalings::scale(caller.user, service.id, input.replicas).await?;

    Ok(json!({ "service_id": service.id, "replicas": input.replicas, "converged": converged }))
}

pub(super) async fn run_backup(caller: &Caller<'_>, input: BackupInput) -> Result<Value, Refusal> {
    let backup = ServiceBackup::find(input.backup_id)
        .await?
        .ok_or_else(crate::http::dto::errors::ApiError::not_found)?;
    caller.service(backup.service_id, ServicePolicy::update).await?;
    actions::backups::run(caller.user, &backup).await?;

    Ok(json!({ "backup_id": backup.id, "status": "queued" }))
}

pub(super) async fn delete_service(caller: &Caller<'_>, input: DeleteServiceInput) -> Result<Value, Refusal> {
    let service = caller.service(input.service_id, ServicePolicy::delete).await?;
    if input.confirm_name != service.name {
        return Err(refused(
            "confirm_name_mismatch",
            "confirm_name is not this service's exact name. Nothing was deleted.",
        ));
    }
    let id = service.id;
    // Forcing past an unreachable server is left to a person in the panel or the API.
    match actions::services::destroy(caller.user, service, false, DeleteMode::HostCleanup).await? {
        Ok(deleted) => Ok(json!({ "service_id": id, "deleted": true, "warnings": deleted.warnings.len() })),
        // The reason may quote the host's output.
        Err(_) => Err(refused(
            "delete_failed",
            "The service was not deleted: its server could not be cleared, or another operation is running.",
        )),
    }
}
