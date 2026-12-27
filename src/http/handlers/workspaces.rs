use laravel::broadcast;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;

use crate::actions::account_sessions;
use crate::events::{AuditRecorded, DashboardInvalidated, DashboardScope, WorkspaceRevoked};
use crate::http::dto::errors::ApiError;
use crate::http::dto::workspaces::SaveWorkspace;
use crate::http::handlers::overview;
use crate::models::{
    ApiToken, AuditChange, InvitationStatus, MailProvider, User, Workspace, WorkspaceInvitation, WorkspaceMember,
    WorkspaceRole,
};

#[derive(Serialize)]
struct MemberView {
    id: u64,
    user_id: u64,
    name: String,
    email: String,
    role: WorkspaceRole,
}

#[derive(Serialize)]
struct InvitationView {
    id: u64,
    email: String,
    role: WorkspaceRole,
    token: String,
    expires_at: laravel::time::Timestamp,
}

#[derive(Serialize)]
struct MailProviderOption {
    id: u64,
    name: String,
    from_address: String,
    is_default: bool,
}

/// What the settings sheet shows: the active workspace's members and the invitations nobody has
/// accepted yet, expired ones included so they can be renewed.
#[derive(Serialize)]
pub struct WorkspaceSettings {
    members: Vec<MemberView>,
    invitations: Vec<InvitationView>,
    /// What an invitation can be emailed through.
    mail_providers: Vec<MailProviderOption>,
}

impl WorkspaceSettings {
    pub async fn load(user: &User) -> laravel::Result<Self> {
        let active = Workspace::active(user).await?;
        let members = WorkspaceMember::query()
            .filter(WorkspaceMember::workspace_id.eq(active.id()))
            .with(WorkspaceMember::user)
            .order_by(WorkspaceMember::id.asc())
            .get()
            .await?
            .into_iter()
            .filter_map(|member| {
                let person = member.user.try_loaded()?;
                Some(MemberView {
                    id: member.id,
                    user_id: person.id,
                    name: person.name.clone(),
                    email: person.email.clone(),
                    role: member.role,
                })
            })
            .collect();

        let invitations = if active.role.can_manage() {
            WorkspaceInvitation::query()
                .filter(
                    WorkspaceInvitation::workspace_id.eq(active.id())
                        & WorkspaceInvitation::status.eq(InvitationStatus::Pending),
                )
                .order_by(WorkspaceInvitation::id.desc())
                .get()
                .await?
                .into_iter()
                .map(|invitation| InvitationView {
                    id: invitation.id,
                    email: invitation.email,
                    role: invitation.role,
                    token: invitation.token,
                    expires_at: invitation.expires_at,
                })
                .collect()
        } else {
            Vec::new()
        };

        let mail_providers = if active.role.can_manage() {
            MailProvider::query()
                .filter(crate::in_workspace!(MailProvider, active.scope()))
                .order_by(MailProvider::id.desc())
                .get()
                .await?
                .into_iter()
                .map(|provider| MailProviderOption {
                    id: provider.id,
                    name: provider.name,
                    from_address: provider.from_address,
                    is_default: provider.is_default,
                })
                .collect()
        } else {
            Vec::new()
        };

        Ok(Self {
            members,
            invitations,
            mail_providers,
        })
    }
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveWorkspace>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::open(&user, form.name.trim(), false).await?;
    workspace.switch_to(&user).await?;

    AuditRecorded::emit(
        &user,
        "workspace.created",
        "access",
        "workspace",
        Some(&workspace.name),
        None,
    )
    .await;

    Ok(redirect!(overview::show).with("status", "Workspace created."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<SaveWorkspace>,
) -> laravel::Result<Redirect> {
    let (mut workspace, role) = managed(&user, id).await?;
    if !role.can_manage() {
        return Err(laravel::abort(403));
    }
    let name = form.name.trim();
    let before = workspace.clone();
    update!(workspace { name: name }).await?;

    AuditRecorded::emit_changed(
        &user,
        "workspace.updated",
        "access",
        "workspace",
        Some(name),
        None,
        AuditChange::between(&before, &workspace).await,
    )
    .await;

    Ok(Redirect::back().with("status", "Workspace updated."))
}

/// Only the owner may delete a workspace, never a personal one or their only one, and only once it
/// holds no servers or projects, so deleting never takes anyone's infrastructure with it.
pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    let (workspace, role) = managed(&user, id).await?;
    if role != WorkspaceRole::Owner {
        return Err(laravel::abort(403));
    }
    if workspace.is_personal {
        invalid!(name => "A personal workspace cannot be deleted.");
    }
    if workspace.is_only_one_of(user.id).await? {
        invalid!(name => "This is your only workspace. Create another one before deleting it.");
    }
    if !workspace.is_empty().await? {
        invalid!(name => "Move or delete this workspace's servers and projects first.");
    }

    let name = workspace.name.clone();
    let members = WorkspaceMember::query()
        .filter(WorkspaceMember::workspace_id.eq(workspace.id))
        .get()
        .await?;
    for member in members {
        revoke(&workspace, member.user_id).await?;
    }
    // Without their workspace these tokens would fall back to another one of the user's.
    ApiToken::query()
        .filter(ApiToken::workspace_id.eq(workspace.id))
        .delete()
        .await?;
    workspace.delete().await?;

    AuditRecorded::emit(&user, "workspace.deleted", "access", "workspace", Some(&name), None).await;

    Ok(redirect!(overview::show).with("status", "Workspace deleted."))
}

/// Takes a workspace away from someone who has lost it, and tells their other open tabs.
pub(super) async fn revoke(workspace: &Workspace, user_id: u64) -> laravel::Result<()> {
    if !workspace.release(user_id).await? {
        DashboardInvalidated::new(user_id, DashboardScope::Settings, None)
            .after_commit()
            .await;
        return Ok(());
    }
    announce(WorkspaceRevoked::new(user_id)).await;

    Ok(())
}

/// Removes someone's access on another person's say, which also ends all their sessions.
pub(super) async fn expel(workspace: &Workspace, user_id: u64) -> laravel::Result<()> {
    workspace.release(user_id).await?;
    account_sessions::sign_out(user_id).await?;
    announce(WorkspaceRevoked::signed_out(user_id)).await;

    Ok(())
}

async fn announce(event: WorkspaceRevoked) {
    if let Err(error) = broadcast::event(event).to_others().await {
        tracing::warn!(%error, "Could not broadcast the revoked workspace");
    }
}

pub(super) async fn managed(user: &User, id: u64) -> laravel::Result<(Workspace, WorkspaceRole)> {
    let workspace = Workspace::find(id).await?.ok_or_else(ApiError::not_found)?;
    let role = workspace.role_of(user.id).await?.ok_or_else(ApiError::not_found)?;

    Ok((workspace, role))
}
