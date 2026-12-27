use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::model::{create, update};
use laravel::prelude::*;

use crate::http::dto::api::devices::{DeviceResource, RegisterDevice};
use crate::http::dto::errors::ApiError;
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::guards::ApiAccess;
use crate::models::{PushDevice, User, Workspace};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<DeviceResource>>> {
    let workspace = Workspace::active(&user).await?.id();
    let page = PushDevice::query()
        .filter(PushDevice::user_id.eq(user.id) & PushDevice::workspace_id.eq(workspace))
        .order_by(PushDevice::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

/// 201 for a new install, 200 when it was already registered.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Extension(ApiAccess(token)): Extension<ApiAccess>,
    Valid(form): Valid<RegisterDevice>,
) -> laravel::Result<(StatusCode, Json<DeviceResource>)> {
    let workspace = Workspace::active(&user).await?.id();
    let existing = PushDevice::query()
        .filter(
            PushDevice::user_id.eq(user.id)
                & PushDevice::workspace_id.eq(workspace)
                & PushDevice::installation_id.eq(form.installation_id.as_str()),
        )
        .first()
        .await?;
    let (status, id) = match existing {
        Some(mut device) => {
            update!(device {
                api_token_id: token.id,
                name: form.name.as_str(),
                platform: form.platform,
                provider: form.provider,
                push_token: form.push_token.as_str(),
                last_seen_at: laravel::now(),
            })
            .await?;
            (StatusCode::OK, device.id)
        }
        None => {
            let device = create!(PushDevice {
                user_id: user.id,
                workspace_id: workspace,
                api_token_id: token.id,
                installation_id: form.installation_id.as_str(),
                name: form.name.as_str(),
                platform: form.platform,
                provider: form.provider,
                push_token: form.push_token.as_str(),
                last_seen_at: laravel::now(),
            })
            .await?;
            (StatusCode::CREATED, device.id)
        }
    };

    Ok((status, Json(PushDevice::find_or_fail(id).await?.into())))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let workspace = Workspace::active(&user).await?.id();
    let device = PushDevice::query()
        .filter(PushDevice::id.eq(id) & PushDevice::user_id.eq(user.id) & PushDevice::workspace_id.eq(workspace))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    device.delete().await?;

    Ok(StatusCode::NO_CONTENT)
}
