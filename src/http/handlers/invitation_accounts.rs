use laravel::auth::Auth;
use laravel::db;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::events::{AuditRecorded, AuditResource};
use crate::http::dto::auth::RegisterForm;
use crate::http::dto::errors::ApiError;
use crate::http::handlers::{invitation_accepts, overview};
use crate::models::{User, WorkspaceInvitation};

/// The only registration open after the first account: for the invited address, while its link works.
pub async fn store(
    auth: Auth<User>,
    Params(token): Params<String>,
    Valid(form): Valid<RegisterForm>,
) -> laravel::Result<Redirect> {
    let invitation = WorkspaceInvitation::open_by_token(&token)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if form.email != invitation.email {
        invalid!(email => "This invitation is for another email address.");
    }

    let (user, workspace) = db::transaction(async |_| {
        let user = User::open_account(&form.name, &invitation.email, &form.password).await?;
        let workspace = invitation.clone().accept(&user).await?;
        Ok((user, workspace))
    })
    .await?;
    auth.login(&user).await?;

    AuditRecorded::on(&user, "auth.registered", (AuditResource::User, &user.email)).await;
    invitation_accepts::record_accepted(&user, &workspace).await;

    Ok(redirect!(overview::show).with("status", "You joined the workspace."))
}
