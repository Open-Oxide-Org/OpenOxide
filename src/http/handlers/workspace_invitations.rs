use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::workspaces::InviteMember;
use crate::mail::WorkspaceInvited;
use crate::models::{
    ActiveWorkspace, InvitationStatus, MailProvider, User, Workspace, WorkspaceInvitation, WorkspaceRole,
};
use crate::services::notifications;

/// A provider may answer with a whole page, and the reason is shown in a toast.
const FAILURE_LENGTH: usize = 300;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<InviteMember>,
) -> laravel::Result<Redirect> {
    let active = Workspace::active(&user).await?;
    authorize_grant(&active, form.role)?;

    let already_member = User::query()
        .filter(User::email.eq(&form.email))
        .first()
        .await?
        .map(|invitee| invitee.id);
    if let Some(invitee_id) = already_member
        && active.workspace.role_of(invitee_id).await?.is_some()
    {
        invalid!(email => "This person is already a member.");
    }

    if let Some(pending) = WorkspaceInvitation::pending_for(active.id(), &form.email).await? {
        authorize_change(&active, &pending)?;
        if pending.is_expired() {
            invalid!(email => "The invitation for this email has expired. Renew or revoke it first.");
        }
        invalid!(email => "An invitation for this email is already pending.");
    }

    let provider = match form.mail_provider_id {
        Some(id) => Some(mail_provider(&active, id).await?),
        None => None,
    };

    let invitation = WorkspaceInvitation::issue(&active.workspace, &user, &form.email, form.role).await?;

    AuditRecorded::emit(
        &user,
        "workspace.member_invited",
        "access",
        "workspace",
        Some(&form.email),
        None,
    )
    .await;

    let status = match provider {
        None => "Invitation created. Share its link with the person.".to_string(),
        Some(provider) => match email_invitation(&provider, &invitation, &active.workspace, &user).await {
            Ok(()) => format!("Invitation emailed to {}.", invitation.email),
            Err(reason) => format!("Invitation created, but the email failed. Share its link instead. {reason}"),
        },
    };

    Ok(Redirect::back().with("status", status))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    let active = Workspace::active(&user).await?;
    let mut invitation = managed(&active, id).await?;
    update!(invitation {
        status: InvitationStatus::Revoked,
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "workspace.invitation_revoked",
        "access",
        "workspace",
        Some(&invitation.email),
        None,
    )
    .await;

    Ok(Redirect::back().with("status", "Invitation revoked."))
}

/// An invitation of the active workspace that the user may renew or revoke, expired or not.
pub(super) async fn managed(active: &ActiveWorkspace, id: u64) -> laravel::Result<WorkspaceInvitation> {
    active.authorize_management()?;
    let invitation = WorkspaceInvitation::query()
        .filter(
            WorkspaceInvitation::id.eq(id)
                & WorkspaceInvitation::workspace_id.eq(active.id())
                & WorkspaceInvitation::status.eq(InvitationStatus::Pending),
        )
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    authorize_change(active, &invitation)?;

    Ok(invitation)
}

/// A provider the active workspace can see, never one that belongs to another workspace.
async fn mail_provider(active: &ActiveWorkspace, id: u64) -> laravel::Result<MailProvider> {
    let provider = MailProvider::query()
        .filter(MailProvider::id.eq(id) & (crate::in_workspace!(MailProvider, active.scope())))
        .first()
        .await?;
    let Some(provider) = provider else {
        invalid!(mail_provider_id => "Choose one of this workspace's mail providers.");
    };

    Ok(provider)
}

/// The invitation is already saved, so a failure is a reason to show rather than an error.
async fn email_invitation(
    provider: &MailProvider,
    invitation: &WorkspaceInvitation,
    workspace: &Workspace,
    inviter: &User,
) -> Result<(), String> {
    let email = laravel::mail::render(WorkspaceInvited::new(invitation, workspace, inviter))
        .map_err(|error| format!("Could not build the email: {error}"))?;

    notifications::mail::send_through(provider, &invitation.email, &email)
        .await
        .map_err(|reason| reason.chars().take(FAILURE_LENGTH).collect())
}

/// Managers bring people in as members; only the owner hands out the admin role.
pub(super) fn authorize_grant(active: &ActiveWorkspace, role: WorkspaceRole) -> laravel::Result<()> {
    active.authorize_management()?;
    if role == WorkspaceRole::Owner {
        invalid!(role => "Choose the admin or member role.");
    }
    if role == WorkspaceRole::Admin && active.role != WorkspaceRole::Owner {
        return Err(laravel::abort(403));
    }

    Ok(())
}

/// Only the owner hands out the admin role, so only they may change an admin's invitation.
pub(super) fn authorize_change(active: &ActiveWorkspace, invitation: &WorkspaceInvitation) -> laravel::Result<()> {
    if invitation.role == WorkspaceRole::Admin && active.role != WorkspaceRole::Owner {
        return Err(laravel::abort(403));
    }

    Ok(())
}
