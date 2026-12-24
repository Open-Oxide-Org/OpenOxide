use laravel::auth::Auth;
use laravel::inertia::Inertia;
use laravel::prelude::*;
use laravel::validation::ValidRequest;

use crate::http::dto::auth::InvitationLoginForm;
use crate::http::dto::errors::ApiError;
use crate::http::handlers::{auth as sessions, invitation_accepts};
use crate::models::{User, WorkspaceInvitation};

/// Signs the invited person in and returns them to the invitation to accept it.
pub async fn store(
    auth: Auth<User>,
    Params(token): Params<String>,
    form: ValidRequest<InvitationLoginForm>,
) -> laravel::Result<Redirect> {
    let invitation = WorkspaceInvitation::open_by_token(&token)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let ip = form.request().ip();

    sessions::attempt(&auth, &invitation.email, &form.password, false, ip).await?;

    Ok(redirect!(invitation_accepts::show, &token))
}

/// Signs out of the wrong account without losing the invitation.
pub async fn destroy(auth: Auth<User>, inertia: Inertia, Params(token): Params<String>) -> laravel::Result<Redirect> {
    auth.logout().await?;
    inertia.clear_history();

    Ok(redirect!(invitation_accepts::show, &token))
}
