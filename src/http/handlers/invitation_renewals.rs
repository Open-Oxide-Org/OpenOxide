use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::handlers::workspace_invitations;
use crate::models::{AuditChange, User, Workspace};

/// Keeps the link and role, and restarts the invitation's days.
pub async fn store(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    let active = Workspace::active(&user).await?;
    let before = workspace_invitations::managed(&active, id).await?;
    let invitation = before.clone().renew().await?;

    AuditRecorded::emit_changed(
        &user,
        "workspace.invitation_renewed",
        "access",
        "workspace",
        Some(&invitation.email),
        None,
        AuditChange::between(&before, &invitation).await,
    )
    .await;

    Ok(Redirect::back().with("status", "Invitation renewed."))
}
