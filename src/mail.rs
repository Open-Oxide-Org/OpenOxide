use laravel::mail::Mailable;

use crate::models::{User, Workspace, WorkspaceInvitation};
use crate::services::agent::releases;

#[derive(Mailable)]
#[mail(subject = "Join {workspace} on {panel}")]
pub struct WorkspaceInvited {
    pub workspace: String,
    pub panel: String,
    pub inviter: String,
    pub email: String,
    pub expires: String,
    pub url: String,
}

impl WorkspaceInvited {
    /// The link uses the configured panel address, never the request's Host header.
    pub fn new(invitation: &WorkspaceInvitation, workspace: &Workspace, inviter: &User) -> Self {
        Self {
            workspace: workspace.name.clone(),
            panel: laravel::config().app.name.clone(),
            inviter: inviter.name.clone(),
            email: invitation.email.clone(),
            expires: invitation.expires_at.strftime("%-d %B %Y, %H:%M UTC").to_string(),
            url: format!("{}/invitations/{}", releases::public_url(), invitation.token),
        }
    }
}
