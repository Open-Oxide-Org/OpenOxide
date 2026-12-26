//! Emptying a table from the studio's object tree.

use laravel::auth::Authenticated;
use laravel::http::StatusCode;
use laravel::prelude::*;

use super::db_studio::Session;
use super::db_studio_objects::{lookup, unknown_kind, unsupported, write};
use crate::http::dto::db_studio::StudioObjectForm;
use crate::models::{Service, User};
use crate::services::studio_objects;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<StudioObjectForm>,
) -> laravel::Result<StatusCode> {
    let wanted = form.object().ok_or_else(unknown_kind)?;
    let mut session = Session::open(&user, service.id, form.target.as_deref(), form.database.as_deref()).await?;
    let object = lookup(&mut session, &wanted).await?;
    let statement = studio_objects::truncate_statement(session.target.engine, &object)
        .ok_or_else(|| unsupported("Only tables can be emptied."))?;
    session.record_write(&user).await;
    session.run(&write(statement)).await?;
    Ok(StatusCode::NO_CONTENT)
}
