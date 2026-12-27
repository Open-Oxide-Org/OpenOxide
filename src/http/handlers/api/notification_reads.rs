use laravel::auth::Authenticated;
use laravel::http::StatusCode;
use laravel::model::update;
use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::models::{InAppNotification, User, Workspace};

pub async fn store(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let workspace = Workspace::active(&user).await?.id();
    let mut notification = InAppNotification::query()
        .filter(
            InAppNotification::id.eq(id)
                & InAppNotification::user_id.eq(user.id)
                & InAppNotification::workspace_id.eq(Some(workspace)),
        )
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    if notification.read_at.is_none() {
        update!(notification {
            read_at: Some(laravel::now()),
        })
        .await?;
    }

    Ok(StatusCode::NO_CONTENT)
}

/// Every unread notification of the token's workspace.
pub async fn store_all(Authenticated(user): Authenticated<User>) -> laravel::Result<StatusCode> {
    let workspace = Workspace::active(&user).await?.id();
    update!(InAppNotification::query().filter(
        InAppNotification::user_id.eq(user.id)
            & InAppNotification::workspace_id.eq(Some(workspace))
            & InAppNotification::read_at.is_null()
    ) {
        read_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;

    Ok(StatusCode::NO_CONTENT)
}
