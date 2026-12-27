//! The studio's object tree: what a database holds, how each thing was defined, and dropping it.

use host_runner::db_studio::{MAX_ROWS, MAX_TIMEOUT_SECS, StudioQueryRequest};
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use serde_json::Value;

use super::db_studio::Session;
use crate::http::dto::db_studio::{
    StudioDefinition, StudioDefinitionQuery, StudioObjectForm, StudioObjects, StudioObjectsQuery,
};
use crate::http::dto::errors::ApiError;
use crate::models::{Service, User};
use crate::services::studio;
use crate::services::studio::objects::{ObjectKind, ObjectRef, StudioObject};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<StudioObjectsQuery>,
) -> laravel::Result<Json<StudioObjects>> {
    let mut session = Session::open(&user, service.id, query.target.as_deref(), query.database.as_deref()).await?;
    let engine = session.target.engine;
    let table = query.table.as_deref().map(|table| (table, query.schema.as_deref()));
    let kinds = match table {
        Some(_) => &[ObjectKind::Column][..],
        None => studio::objects::tree_kinds(engine),
    };
    let mut found = StudioObjects {
        objects: Vec::new(),
        truncated: false,
        warnings: Vec::new(),
    };
    for &kind in kinds {
        let Some(statement) = studio::objects::listing(engine, kind, None, table) else {
            continue;
        };
        // One refused catalog must not hide the others.
        match session.run(&read(statement)).await {
            Ok(result) => {
                found.truncated |= result.truncated;
                found.objects.extend(studio::objects::objects(kind, &result.rows));
            }
            Err(error) if table.is_some() => return Err(error),
            Err(error) => found.warnings.push(error.to_string()),
        }
    }
    Ok(Json(found))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<StudioDefinitionQuery>,
) -> laravel::Result<Json<StudioDefinition>> {
    let wanted = query.object().ok_or_else(unknown_kind)?;
    let mut session = Session::open(&user, service.id, query.target.as_deref(), query.database.as_deref()).await?;
    let object = lookup(&mut session, &wanted).await?;
    let lookup = studio::objects::definition(session.target.engine, &object)
        .ok_or_else(|| unsupported("This engine keeps no definition for this object."))?;
    let result = session.run(&read(lookup.statement)).await?;
    let definition = match result.rows.first().and_then(|row| row.get(lookup.column)) {
        Some(Value::String(text)) => text.clone(),
        _ => {
            return Err(unsupported(
                "The database returned no definition. It may have been made by a constraint, or your user may not read it.",
            ));
        }
    };
    Ok(Json(StudioDefinition { definition }))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<StudioObjectForm>,
) -> laravel::Result<StatusCode> {
    let wanted = form.object().ok_or_else(unknown_kind)?;
    let mut session = Session::open(&user, service.id, form.target.as_deref(), form.database.as_deref()).await?;
    let object = lookup(&mut session, &wanted).await?;
    let statement = studio::objects::drop_statement(session.target.engine, &object)
        .ok_or_else(|| unsupported("This object cannot be dropped on its own; it belongs to a constraint."))?;
    session.record_write(&user).await;
    session.run(&write(statement)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The object as the catalog has it now, so no statement is built from the client's words.
pub(super) async fn lookup(session: &mut Session, wanted: &ObjectRef) -> laravel::Result<StudioObject> {
    let statement = studio::objects::listing(session.target.engine, wanted.kind, Some(&wanted.name), None)
        .ok_or_else(|| unsupported("This engine has no such objects."))?;
    let result = session.run(&read(statement)).await?;
    studio::objects::find(studio::objects::objects(wanted.kind, &result.rows), wanted).ok_or_else(|| {
        ApiError::response(
            StatusCode::NOT_FOUND,
            "object_not_found",
            format!("{} no longer exists. Refresh the tree.", wanted.name),
        )
    })
}

fn read(statement: String) -> StudioQueryRequest {
    request(statement, true)
}

pub(super) fn write(statement: String) -> StudioQueryRequest {
    request(statement, false)
}

fn request(query: String, read_only: bool) -> StudioQueryRequest {
    StudioQueryRequest {
        query,
        read_only,
        limit: Some(MAX_ROWS),
        timeout_secs: Some(MAX_TIMEOUT_SECS),
    }
}

pub(super) fn unknown_kind() -> laravel::Error {
    unsupported("Unknown object kind.")
}

pub(super) fn unsupported(message: &str) -> laravel::Error {
    ApiError::response(StatusCode::UNPROCESSABLE_ENTITY, "unsupported_object", message)
}
