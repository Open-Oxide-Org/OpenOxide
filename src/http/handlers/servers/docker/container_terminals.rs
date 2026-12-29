use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use serde_json::{Value, json};

use super::administered;
use crate::actions::terminal_audit::{self, TerminalTarget};
use crate::http::dto::docker::docker_error;
use crate::http::dto::errors::ApiError;
use crate::http::dto::servers::OpenTerminalInput;
use crate::http::handlers::servers;
use crate::models::User;
use crate::services::server::docker::{self, DockerObjectId, containers};
use crate::services::terminal;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<OpenTerminalInput>,
) -> laravel::Result<Json<Value>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&container).map_err(docker_error)?;
    // The SSH key is only the fallback transport; a live agent host needs none.
    servers::authorized_key(&user, &server).await?;

    let mut name = id.to_string();
    let opened = async {
        let docker = docker::cli(&server, docker::LIST_TIMEOUT).map_err(|failure| failure.to_string())?;
        let target = containers::find(&server, &docker, &id)
            .await
            .map_err(|failure| failure.to_string())?;
        name.clone_from(&target.name);
        let (cols, rows) = (form.cols.unwrap_or(100), form.rows.unwrap_or(28));
        terminal::open_container_session(&server, target.id.as_str(), user.id, cols, rows, form.shell.as_deref()).await
    }
    .await;
    let error = opened.as_ref().err().map(String::as_str);
    terminal_audit::record(&user, &server, TerminalTarget::Container(&name), error).await;

    let (ticket, ws_port) =
        opened.map_err(|error| ApiError::response(StatusCode::BAD_GATEWAY, "terminal_failed", error))?;
    let transport = terminal::transport_of(&ticket);
    Ok(Json(
        json!({ "ticket": ticket, "ws_port": ws_port, "transport": transport }),
    ))
}
