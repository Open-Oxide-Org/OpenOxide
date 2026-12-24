use laravel::auth::Auth;
use laravel::http::StatusCode;
use laravel::inertia::{self, props};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::handlers::overview;
use crate::models::{InvitationStatus, User, Workspace, WorkspaceInvitation, WorkspaceRole};

/// What the person opening the link can do next.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum InvitationStep {
    Accept,
    SwitchAccount,
    SignIn,
    CreateAccount,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ClosedReason {
    Invalid,
    Accepted,
    Revoked,
    Expired,
}

#[derive(Serialize)]
struct InvitationPage {
    token: String,
    workspace_name: String,
    role: WorkspaceRole,
    email: String,
    inviter: Option<String>,
    expires_at: Timestamp,
    step: InvitationStep,
}

/// Public, so someone without an account can open the link they were sent.
pub async fn show(auth: Auth<User>, Params(token): Params<String>) -> laravel::Result<Response> {
    let Some(invitation) = WorkspaceInvitation::by_token(&token).await? else {
        return Ok(closed(ClosedReason::Invalid));
    };
    match invitation.status {
        InvitationStatus::Accepted => return Ok(closed(ClosedReason::Accepted)),
        InvitationStatus::Revoked => return Ok(closed(ClosedReason::Revoked)),
        InvitationStatus::Pending if invitation.is_expired() => return Ok(closed(ClosedReason::Expired)),
        InvitationStatus::Pending => {}
    }
    let Some(workspace) = Workspace::find(invitation.workspace_id).await? else {
        return Ok(closed(ClosedReason::Invalid));
    };

    let step = match auth.user().await? {
        Some(user) if invitation.is_for(&user) => InvitationStep::Accept,
        Some(_) => InvitationStep::SwitchAccount,
        None if invitation.has_account().await? => InvitationStep::SignIn,
        None => InvitationStep::CreateAccount,
    };
    let inviter = User::find(invitation.invited_by).await?.map(|inviter| inviter.name);

    Ok(inertia::render(
        "AcceptInvitation",
        props! {
            invitation => InvitationPage {
                token,
                workspace_name: workspace.name,
                role: invitation.role,
                email: invitation.email,
                inviter,
                expires_at: invitation.expires_at,
                step,
            },
        },
    )
    .into_response())
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(token): Params<String>,
) -> laravel::Result<Redirect> {
    let invitation = WorkspaceInvitation::open_by_token(&token)
        .await?
        .filter(|invitation| invitation.is_for(&user))
        .ok_or_else(ApiError::not_found)?;
    let workspace = invitation.accept(&user).await?;

    record_accepted(&user, &workspace).await;

    Ok(redirect!(overview::show).with("status", "You joined the workspace."))
}

/// Logged in the workspace that was joined, not the one the user came from.
pub(super) async fn record_accepted(user: &User, workspace: &Workspace) {
    let mut user = user.clone();
    user.active_workspace_id = Some(workspace.id);

    AuditRecorded::emit(
        &user,
        "workspace.invitation_accepted",
        "access",
        "workspace",
        Some(&workspace.name),
        None,
    )
    .await;
}

fn closed(reason: ClosedReason) -> Response {
    let page = inertia::render("InvitationClosed", props! { reason => reason });

    (StatusCode::NOT_FOUND, page).into_response()
}
