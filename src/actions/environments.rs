//! Environment changes, shared by every surface. Callers authorize the project or environment first.

use laravel::model::{create, update};
use laravel::validation::invalid;

use crate::events::AuditRecorded;
use crate::http::dto::environments::{SaveEnvironment, UpdateEnvironment};
use crate::models::{AuditChange, Environment, Project, Service, User};

async fn ensure_name_is_free(project_id: u64, name: &str, except: Option<u64>) -> laravel::Result<()> {
    let taken = Environment::query()
        .filter(Environment::project_id.eq(project_id) & Environment::name.eq(name))
        .first()
        .await?;
    if taken.is_some_and(|environment| Some(environment.id) != except) {
        invalid!(name => "An environment with this name already exists.");
    }
    Ok(())
}

pub async fn create(user: &User, project: &Project, form: &SaveEnvironment) -> laravel::Result<Environment> {
    ensure_name_is_free(project.id, &form.name, None).await?;
    let environment = create!(Environment {
        project_id: project.id,
        name: form.name.as_str(),
        description: form.description.as_deref(),
    })
    .await?;

    AuditRecorded::emit(
        user,
        "environment.created",
        "deployments",
        "environment",
        Some(&form.name),
        None,
    )
    .await;

    Ok(environment)
}

pub async fn update(
    user: &User,
    mut environment: Environment,
    form: &UpdateEnvironment,
) -> laravel::Result<Environment> {
    ensure_name_is_free(environment.project_id, &form.name, Some(environment.id)).await?;
    let before = environment.clone();
    update!(environment {
        name: &form.name,
        description: form.description.as_deref(),
    })
    .await?;

    AuditRecorded::emit_changed(
        user,
        "environment.updated",
        "deployments",
        "environment",
        Some(&form.name),
        None,
        AuditChange::between(&before, &environment).await,
    )
    .await;

    Ok(environment)
}

/// A project keeps at least one environment, and one with services cannot go.
pub async fn delete(user: &User, environment: Environment) -> laravel::Result<()> {
    let siblings = Environment::query()
        .filter(Environment::project_id.eq(environment.project_id))
        .count()
        .await?;
    if siblings <= 1 {
        invalid!(environment => "A project needs at least one environment.");
    }
    let services = Service::query()
        .filter(Service::environment_id.eq(Some(environment.id)))
        .count()
        .await?;
    if services > 0 {
        invalid!(environment => format!("Move or delete the {services} service(s) in this environment first."));
    }
    let name = environment.name.clone();
    environment.delete().await?;

    AuditRecorded::emit(
        user,
        "environment.deleted",
        "deployments",
        "environment",
        Some(&name),
        None,
    )
    .await;

    Ok(())
}
