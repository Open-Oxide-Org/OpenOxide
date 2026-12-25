use laravel::auth::Authenticated;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::events::AuditRecorded;
use crate::http::dto::services::LinkService;
use crate::models::{AuditChange, Service, ServicePolicy, User};
use crate::services::service_links::{LinkChange, plan_link};

/// Points one service at another: a new variable, or a libSQL replica's primary. Nothing that is
/// already set is replaced, and the running containers pick it up on their next deploy.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<LinkService>,
) -> laravel::Result<Redirect> {
    let mut service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;
    let Some(target) = Service::find(form.target_service_id)
        .await?
        .filter(|target| target.project_id == service.project_id && target.id != service.id)
    else {
        invalid!(target_service_id => "Pick another service of this project.");
    };

    let change = match plan_link(&service, &target, form.env_key.as_deref()).await? {
        Ok(change) => change,
        Err(error) => invalid!(env_key => error),
    };
    let before = service.clone();
    match change {
        LinkChange::Variables(env_vars) => {
            update!(service {
                env_vars_encrypted: Some(env_vars.as_str()),
            })
            .await?;
        }
        LinkChange::Replica(primary_url) => {
            update!(service {
                sqld_node: "replica",
                sqld_primary_url: Some(primary_url.as_str()),
            })
            .await?;
        }
    }

    AuditRecorded::emit_changed(
        &user,
        "service.updated",
        "deployments",
        "service",
        Some(&service.name),
        None,
        AuditChange::between(&before, &service).await,
    )
    .await;

    Ok(redirect!(crate::http::handlers::projects::show, service.project_id)
        .with("status", "Services linked. Redeploy to apply."))
}
