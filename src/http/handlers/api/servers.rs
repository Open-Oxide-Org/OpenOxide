use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::servers::{CreatedServerResource, PatchServer, ServerResource};
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::dto::servers::{DeleteServer, StoreServer};
use crate::models::{Server, ServerPolicy, User, Workspace};
use crate::services::agent::AgentRegistry;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<ServerResource>>> {
    let scope = Workspace::active(&user).await?.scope();
    let page = Server::query()
        .filter(crate::workspace_servers!(scope))
        .order_by(Server::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<ServerResource>> {
    Ok(Json(lookup::server(&user, id).await?.into()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreServer>,
) -> laravel::Result<(StatusCode, Json<CreatedServerResource>)> {
    lookup::ensure_ssh_key(&user, Some(form.ssh_key_id)).await?;
    let created = actions::servers::create(&user, &form).await?;
    let server = Server::query().find_or_fail(created.server.id).await?;

    Ok((
        StatusCode::CREATED,
        Json(CreatedServerResource::new(server, created.bootstrap)),
    ))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(patch): Valid<PatchServer>,
) -> laravel::Result<Json<ServerResource>> {
    let server = lookup::server(&user, id).await?;
    let sent_key = patch.ssh_key_id.present().copied();
    // The local server keeps the panel's own key, which is not a resource a token can name.
    lookup::ensure_ssh_key(&user, sent_key.filter(|key| Some(*key) != server.ssh_key_id)).await?;
    let form = patch.onto(&server);
    let server = actions::servers::update(&user, server, &form).await?;

    Ok(Json(server.into()))
}

/// 204, or 200 with what the host could not clean up.
pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    registry: Inject<AgentRegistry>,
    Query(q): Query<DeleteServer>,
) -> laravel::Result<Response> {
    let server = lookup::server(&user, id).await?;
    user.authorize(ServerPolicy::delete, &server).await?;
    let deleted = actions::servers::delete(&user, &registry, server, q.force, q.remove_node).await??;

    if deleted.removal.is_none() && deleted.agent_warning.is_none() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let body = serde_json::json!({ "swarm_node": deleted.removal, "warning": deleted.agent_warning });
    Ok(Json(body).into_response())
}
