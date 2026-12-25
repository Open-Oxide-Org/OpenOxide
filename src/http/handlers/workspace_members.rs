use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;
use serde_json::json;

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::workspaces::ChangeMemberRole;
use crate::http::handlers::{overview, workspaces};
use crate::models::{AuditChange, User, Workspace, WorkspaceMember, WorkspaceRole};

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<ChangeMemberRole>,
) -> laravel::Result<Redirect> {
    let active = Workspace::active(&user).await?;
    active.authorize_management()?;
    let mut member = find(active.id(), id).await?;
    if form.role == WorkspaceRole::Owner || member.role == WorkspaceRole::Owner {
        invalid!(role => "The owner's role cannot be changed.");
    }
    if member.role == WorkspaceRole::Admin && active.role != WorkspaceRole::Owner {
        return Err(laravel::abort(403));
    }
    if form.role == WorkspaceRole::Admin && active.role != WorkspaceRole::Owner {
        return Err(laravel::abort(403));
    }
    let before = member.clone();
    update!(member { role: form.role }).await?;

    let whose = User::find(member.user_id)
        .await?
        .map(|member| json!({ "member": member.email }).to_string());
    AuditRecorded::emit_changed(
        &user,
        "workspace.member_role_changed",
        "access",
        "workspace",
        Some(&active.workspace.name),
        whose.as_deref(),
        AuditChange::between(&before, &member).await,
    )
    .await;

    Ok(Redirect::back().with("status", "Role updated."))
}

/// Removes a member, signing them out, or lets any member but the owner leave.
pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    let active = Workspace::active(&user).await?;
    let member = find(active.id(), id).await?;
    let leaving = member.user_id == user.id;
    if !leaving {
        active.authorize_management()?;
        if member.role == WorkspaceRole::Admin && active.role != WorkspaceRole::Owner {
            return Err(laravel::abort(403));
        }
    }
    if member.role == WorkspaceRole::Owner {
        invalid!(role => "The owner cannot be removed. Delete the workspace instead.");
    }

    let removed = member.user_id;
    member.delete().await?;
    if leaving {
        workspaces::revoke(&active.workspace, removed).await?;
    } else {
        workspaces::expel(&active.workspace, removed).await?;
    }

    AuditRecorded::emit(
        &user,
        "workspace.member_removed",
        "access",
        "workspace",
        Some(&active.workspace.name),
        None,
    )
    .await;

    if leaving {
        return Ok(redirect!(overview::show).with("status", "You left the workspace."));
    }

    Ok(Redirect::back().with("status", "Member removed."))
}

async fn find(workspace_id: u64, id: u64) -> laravel::Result<WorkspaceMember> {
    WorkspaceMember::query()
        .filter(WorkspaceMember::id.eq(id) & WorkspaceMember::workspace_id.eq(workspace_id))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)
}
