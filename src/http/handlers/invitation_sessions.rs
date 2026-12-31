use laravel::auth::{Auth, TwoFactorRequired};
use laravel::inertia::Inertia;
use laravel::prelude::*;

use crate::http::dto::auth::InvitationLoginForm;
use crate::http::dto::errors::ApiError;
use crate::http::handlers::invitation_accepts;
use crate::models::{User, WorkspaceInvitation};

/// Signs the invited person in and returns them to the invitation to accept it.
pub async fn store(
    auth: Auth<User>,
    Params(token): Params<String>,
    session: Session,
    Valid(form): Valid<InvitationLoginForm>,
) -> laravel::Result<Redirect> {
    let invitation = WorkspaceInvitation::open_by_token(&token)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if let Err(error) = auth.attempt(&invitation.email, &form.password).await {
        // The challenge finishes the login elsewhere, so tell it where to come back to.
        if error.downcast_ref::<TwoFactorRequired>().is_some() {
            let page = laravel::url::route(invitation_accepts::show, &token)?;
            session.put("url.intended", page);
        }
        return Err(error);
    }

    Ok(redirect!(invitation_accepts::show, &token))
}

/// Signs out of the wrong account without losing the invitation.
pub async fn destroy(auth: Auth<User>, inertia: Inertia, Params(token): Params<String>) -> laravel::Result<Redirect> {
    auth.logout().await?;
    inertia.clear_history();

    Ok(redirect!(invitation_accepts::show, &token))
}
