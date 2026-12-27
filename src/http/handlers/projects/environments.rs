use laravel::auth::Authenticated;
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::environments::{SaveEnvironment, UpdateEnvironment};
use crate::http::handlers::projects;
use crate::models::{Environment, EnvironmentPolicy, Project, ProjectPolicy, User};

pub async fn store(
    Authenticated(user): Authenticated<User>,
    project: Project,
    Valid(form): Valid<SaveEnvironment>,
) -> laravel::Result<Redirect> {
    user.authorize(ProjectPolicy::update, &project).await?;
    actions::environments::create(&user, &project, &form).await?;

    Ok(redirect!(projects::show, &project).with("status", "Environment created."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    environment: Environment,
    Valid(form): Valid<UpdateEnvironment>,
) -> laravel::Result<Redirect> {
    let env = Environment::query()
        .with(Environment::project)
        .find_or_fail(environment.id)
        .await?;
    user.authorize(EnvironmentPolicy::update, &env).await?;
    let project_id = env.project_id;
    actions::environments::update(&user, env, &form).await?;

    Ok(redirect!(projects::show, project_id).with("status", "Environment updated."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, environment: Environment) -> laravel::Result<Redirect> {
    let env = Environment::query()
        .with(Environment::project)
        .find_or_fail(environment.id)
        .await?;
    user.authorize(EnvironmentPolicy::delete, &env).await?;
    let project_id = env.project_id;
    actions::environments::delete(&user, env).await?;

    Ok(redirect!(projects::show, project_id).with("status", "Environment deleted."))
}
