use laravel::db;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::events::AuditRecorded;
use crate::http::dto::workspaces::CreateMemberAccount;
use crate::http::handlers::workspace_invitations::{authorize_change, authorize_grant};
use crate::models::{InvitationStatus, User, Workspace, WorkspaceInvitation};

const HAS_ACCOUNT: &str = "This email already has an account. Send an invitation instead.";

/// Opens an account with a first password and adds it to the active workspace. An existing
/// account is never touched: its owner joins by invitation.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<CreateMemberAccount>,
) -> laravel::Result<Redirect> {
    let active = Workspace::active(&user).await?;
    authorize_grant(&active, form.role)?;
    if User::query().filter(User::email.eq(&form.email)).exists().await? {
        invalid!(email => HAS_ACCOUNT);
    }
    let pending = WorkspaceInvitation::pending_for(active.id(), &form.email).await?;
    if let Some(pending) = &pending {
        authorize_change(&active, pending)?;
    }

    let name = form.email.split('@').next().unwrap_or(&form.email);
    let opened = db::transaction(async |_| {
        let account = User::open_account(name, &form.email, &form.password).await?;
        active.workspace.join(&account, form.role).await?;
        // The person is in now, so a link sent earlier has nothing left to do.
        if let Some(mut pending) = pending.clone() {
            update!(pending {
                status: InvitationStatus::Revoked,
            })
            .await?;
        }
        Ok(())
    })
    .await;
    match opened {
        Err(error) if db::is_unique_violation(&error) => invalid!(email => HAS_ACCOUNT),
        opened => opened?,
    }

    AuditRecorded::emit(
        &user,
        "workspace.member_created",
        "access",
        "workspace",
        Some(&form.email),
        None,
    )
    .await;

    Ok(Redirect::back().with("status", "User created. They can sign in with the password you set."))
}
