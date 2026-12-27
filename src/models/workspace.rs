use laravel::db;
use laravel::model::{BelongsTo, create, model, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::User;

/// What a member may do in a workspace. Everyone uses its resources; settings and members are for
/// `Admin` and up, and only the `Owner` can delete it or hand out the `Admin` role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceRole {
    Member,
    Admin,
    Owner,
}

impl WorkspaceRole {
    pub fn can_manage(self) -> bool {
        self >= Self::Admin
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum InvitationStatus {
    Pending,
    Accepted,
    Revoked,
}

#[model]
pub struct Workspace {
    pub id: u64,
    pub name: String,
    pub slug: String,
    pub owner_id: u64,
    #[default]
    pub is_personal: bool,
    /// Where the photo is kept on the storage disk.
    pub photo_path: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct WorkspaceMember {
    pub id: u64,
    pub workspace_id: u64,
    pub user_id: u64,
    pub role: WorkspaceRole,
    /// Pinned to the top of this member's workspace list; at most one per user.
    #[default]
    pub starred: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
}

#[model]
pub struct WorkspaceInvitation {
    pub id: u64,
    pub workspace_id: u64,
    pub email: String,
    pub role: WorkspaceRole,
    pub token: String,
    pub status: InvitationStatus,
    pub invited_by: u64,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

const INVITATION_DAYS: i64 = 7;

impl WorkspaceInvitation {
    pub fn is_expired(&self) -> bool {
        self.expires_at < laravel::now().into()
    }

    pub fn is_open(&self) -> bool {
        self.status == InvitationStatus::Pending && !self.is_expired()
    }

    /// Whether the invitation is addressed to `user`.
    pub fn is_for(&self, user: &User) -> bool {
        self.email.eq_ignore_ascii_case(&user.email)
    }

    pub async fn has_account(&self) -> laravel::Result<bool> {
        User::query().filter(User::email.eq(&self.email)).exists().await
    }

    pub async fn by_token(token: &str) -> laravel::Result<Option<Self>> {
        WorkspaceInvitation::query()
            .filter(WorkspaceInvitation::token.eq(token))
            .first()
            .await
    }

    pub async fn open_by_token(token: &str) -> laravel::Result<Option<Self>> {
        Ok(Self::by_token(token).await?.filter(Self::is_open))
    }

    /// The invitation for `email` that was neither accepted nor revoked, even if it has expired.
    pub async fn pending_for(workspace_id: u64, email: &str) -> laravel::Result<Option<Self>> {
        WorkspaceInvitation::query()
            .filter(
                WorkspaceInvitation::workspace_id.eq(workspace_id)
                    & WorkspaceInvitation::email.eq(email)
                    & WorkspaceInvitation::status.eq(InvitationStatus::Pending),
            )
            .first()
            .await
    }

    pub async fn issue(
        workspace: &Workspace,
        inviter: &User,
        email: &str,
        role: WorkspaceRole,
    ) -> laravel::Result<Self> {
        create!(WorkspaceInvitation {
            workspace_id: workspace.id,
            email: email,
            role: role,
            token: laravel::str::random(40),
            status: InvitationStatus::Pending,
            invited_by: inviter.id,
            expires_at: Self::next_expiry(),
        })
        .await
    }

    pub async fn renew(mut self) -> laravel::Result<Self> {
        update!(self {
            expires_at: Self::next_expiry(),
        })
        .await?;

        Ok(self)
    }

    fn next_expiry() -> Timestamp {
        laravel::now().plus(INVITATION_DAYS.days()).into()
    }

    /// Joins `user` to the workspace and makes it the one they are working in.
    pub async fn accept(mut self, user: &User) -> laravel::Result<Workspace> {
        let workspace = Workspace::find(self.workspace_id)
            .await?
            .ok_or_else(|| laravel::abort(404))?;
        update!(self {
            status: InvitationStatus::Accepted,
        })
        .await?;
        workspace.join(user, self.role).await?;

        Ok(workspace)
    }
}

impl WorkspaceMember {
    pub async fn count_owners(workspace_id: u64) -> laravel::Result<u64> {
        WorkspaceMember::query()
            .filter(WorkspaceMember::workspace_id.eq(workspace_id) & WorkspaceMember::role.eq(WorkspaceRole::Owner))
            .count()
            .await
    }

    /// Stars or unstars this membership. Starring takes the star off the user's other workspaces.
    pub async fn star(mut self, starred: bool) -> laravel::Result<()> {
        db::transaction(async |_| {
            if starred {
                // Locked, so two tabs starring at once cannot both keep their star.
                User::query()
                    .filter(User::id.eq(self.user_id))
                    .lock_for_update()
                    .first()
                    .await?;
                update!(WorkspaceMember::query().filter(
                    WorkspaceMember::user_id.eq(self.user_id)
                        & WorkspaceMember::id.ne(self.id)
                        & WorkspaceMember::starred.eq(true)
                ) { starred: false })
                .await?;
            }
            update!(self { starred: starred }).await?;

            Ok(())
        })
        .await
    }
}

impl Workspace {
    /// Where members load the photo from. The stored name changes with every upload, so a
    /// replaced photo is never served from a browser's cache.
    pub fn photo_url(&self) -> Option<String> {
        let path = self.photo_path.as_deref()?;
        let version = path.rsplit('/').next().unwrap_or(path);

        Some(format!("/workspaces/{}/photo?v={version}", self.id))
    }

    /// Like [`Self::photo_url`], for a bearer token rather than a browser session.
    pub fn api_avatar_url(&self) -> Option<String> {
        let path = self.photo_path.as_deref()?;
        let version = path.rsplit('/').next().unwrap_or(path);

        Some(format!("/api/v1/workspace/avatar?v={version}"))
    }

    /// The user's workspaces, starred ones first, each group in creation order.
    pub async fn for_user(user_id: u64) -> laravel::Result<Vec<(Workspace, WorkspaceRole, bool)>> {
        let memberships = WorkspaceMember::query()
            .filter(WorkspaceMember::user_id.eq(user_id))
            .get()
            .await?;
        let ids: Vec<_> = memberships.iter().map(|member| member.workspace_id).collect();
        let workspaces = Workspace::query()
            .filter(Workspace::id.is_in(ids))
            .order_by(Workspace::id.asc())
            .get()
            .await?;

        let mut listed: Vec<_> = workspaces
            .into_iter()
            .filter_map(|workspace| {
                let member = memberships.iter().find(|m| m.workspace_id == workspace.id)?;
                Some((workspace, member.role, member.starred))
            })
            .collect();
        listed.sort_by_key(|(_, _, starred)| !starred);

        Ok(listed)
    }

    pub async fn role_of(&self, user_id: u64) -> laravel::Result<Option<WorkspaceRole>> {
        Ok(WorkspaceMember::query()
            .filter(WorkspaceMember::workspace_id.eq(self.id) & WorkspaceMember::user_id.eq(user_id))
            .first()
            .await?
            .map(|member| member.role))
    }

    /// Creates a workspace that `owner` owns, with the owner as its first member.
    pub async fn open(owner: &User, name: &str, is_personal: bool) -> laravel::Result<Workspace> {
        let workspace = create!(Workspace {
            name: name,
            slug: Self::unique_slug(name).await?,
            owner_id: owner.id,
            is_personal: is_personal,
        })
        .await?;
        create!(WorkspaceMember {
            workspace_id: workspace.id,
            user_id: owner.id,
            role: WorkspaceRole::Owner,
        })
        .await?;

        Ok(workspace)
    }

    /// Makes `user` a member, unless they are one already, and this the workspace they work in.
    pub async fn join(&self, user: &User, role: WorkspaceRole) -> laravel::Result<()> {
        if self.role_of(user.id).await?.is_none() {
            create!(WorkspaceMember {
                workspace_id: self.id,
                user_id: user.id,
                role: role,
            })
            .await?;
        }

        self.switch_to(user).await
    }

    pub async fn switch_to(&self, user: &User) -> laravel::Result<()> {
        let mut user = user.clone();
        update!(user {
            active_workspace_id: Some(self.id),
        })
        .await?;

        Ok(())
    }

    /// Moves `user` off this workspace, to another they belong to or to none. Says whether they
    /// were working in it.
    pub async fn release(&self, user_id: u64) -> laravel::Result<bool> {
        let Some(mut user) = User::find(user_id).await? else {
            return Ok(false);
        };
        if user.active_workspace_id != Some(self.id) {
            return Ok(false);
        }
        let next = Self::for_user(user_id)
            .await?
            .into_iter()
            .map(|(workspace, ..)| workspace.id)
            .find(|id| *id != self.id);
        update!(user {
            active_workspace_id: next,
        })
        .await?;

        Ok(true)
    }

    /// The workspace the user is working in: the one they last switched to while still a member,
    /// else the first they belong to. A user with none (an account that predates workspaces, or one
    /// made outside registration) gets a personal one holding what they already own.
    pub async fn active(user: &User) -> laravel::Result<ActiveWorkspace> {
        // Boxed so its state is not copied into every handler future, which tests poll on a small stack.
        Box::pin(Self::resolve_active(user)).await
    }

    async fn resolve_active(user: &User) -> laravel::Result<ActiveWorkspace> {
        if let Some(id) = user.active_workspace_id
            && let Some(workspace) = Workspace::find(id).await?
            && let Some(role) = workspace.role_of(user.id).await?
        {
            return Ok(ActiveWorkspace::new(user.id, workspace, role));
        }

        let mut workspaces = Self::for_user(user.id).await?.into_iter();
        let (workspace, role) = match workspaces.next() {
            Some((workspace, role, _)) => (workspace, role),
            None => (Self::open_personal(user).await?, WorkspaceRole::Owner),
        };
        workspace.switch_to(user).await?;

        Ok(ActiveWorkspace::new(user.id, workspace, role))
    }

    pub async fn personal_of(user_id: u64) -> laravel::Result<Option<Workspace>> {
        Workspace::query()
            .filter(Workspace::owner_id.eq(user_id) & Workspace::is_personal.eq(true))
            .first()
            .await
    }

    /// The installer's workspace, and everything set up in it, passes to the first account.
    pub async fn take_over_personal(user: &User) -> laravel::Result<()> {
        let Some(mut workspace) = Self::personal_of(user.id).await? else {
            Self::open_personal(user).await?;
            return Ok(());
        };
        let name = format!("{}'s workspace", user.name);
        update!(workspace { name: name }).await?;

        Ok(())
    }

    pub async fn open_personal(user: &User) -> laravel::Result<Workspace> {
        let workspace = Self::open(user, &format!("{}'s workspace", user.name), true).await?;
        workspace.switch_to(user).await?;
        Box::pin(workspace.adopt_orphans(user.id)).await?;

        Ok(workspace)
    }

    /// Rows made before workspaces existed, or outside a request, belong to their creator's personal one.
    async fn adopt_orphans(&self, user_id: u64) -> laravel::Result<()> {
        macro_rules! adopt {
            ($($model:ident),+) => {$(
                update!($model::query().filter($model::user_id.eq(user_id) & $model::workspace_id.is_null()) {
                    workspace_id: Some(self.id),
                })
                .await?;
            )+};
        }
        use crate::models::{
            ApiToken, Certificate, Destination, DnsProvider, GitProvider, MailProvider, NotificationChannel, Project,
            Registry, Schedule, Server, SshKey, Tag, VaultProvider,
        };
        adopt!(
            Project,
            Server,
            SshKey,
            GitProvider,
            Registry,
            Destination,
            Certificate,
            NotificationChannel,
            VaultProvider,
            Schedule,
            ApiToken,
            Tag,
            MailProvider,
            DnsProvider
        );

        Ok(())
    }

    async fn unique_slug(name: &str) -> laravel::Result<String> {
        let base = match name.slug() {
            slug if slug.is_empty() => "workspace".to_string(),
            slug => slug,
        };
        let mut candidate = base.clone();
        let mut suffix = 1;
        while Workspace::query()
            .filter(Workspace::slug.eq(&candidate))
            .exists()
            .await?
        {
            suffix += 1;
            candidate = format!("{base}-{suffix}");
        }

        Ok(candidate)
    }

    /// Whether `user_id` belongs to no other workspace.
    pub async fn is_only_one_of(&self, user_id: u64) -> laravel::Result<bool> {
        let others = WorkspaceMember::query()
            .filter(WorkspaceMember::user_id.eq(user_id) & WorkspaceMember::workspace_id.ne(self.id))
            .exists()
            .await?;

        Ok(!others)
    }

    /// A workspace that still holds servers or projects cannot be deleted, so nothing is lost with it.
    pub async fn is_empty(&self) -> laravel::Result<bool> {
        use crate::models::{Project, Server};
        let projects = Project::query()
            .filter(Project::workspace_id.eq(self.id))
            .exists()
            .await?;
        let servers = Server::query()
            .filter(Server::workspace_id.eq(self.id))
            .exists()
            .await?;

        Ok(!projects && !servers)
    }
}

/// The workspace a request works in, with the signed-in user's role there.
#[derive(Clone, Debug)]
pub struct ActiveWorkspace {
    pub workspace: Workspace,
    pub role: WorkspaceRole,
    user_id: u64,
}

impl ActiveWorkspace {
    fn new(user_id: u64, workspace: Workspace, role: WorkspaceRole) -> Self {
        Self {
            workspace,
            role,
            user_id,
        }
    }

    pub fn id(&self) -> u64 {
        self.workspace.id
    }

    pub fn scope(&self) -> Scope {
        let adopts = self.workspace.is_personal && self.workspace.owner_id == self.user_id;
        Scope {
            workspace_id: self.workspace.id,
            orphan_owner: if adopts { self.user_id } else { 0 },
            viewer: self.user_id,
        }
    }

    /// Settings, members and invitations.
    pub fn authorize_management(&self) -> laravel::Result<()> {
        if self.role.can_manage() {
            Ok(())
        } else {
            Err(laravel::abort(403))
        }
    }
}

/// Which rows a workspace shows: its own, plus, for a personal one, its owner's rows that no
/// workspace has claimed yet (made by a background job, say).
#[derive(Clone, Copy, Debug)]
pub struct Scope {
    pub workspace_id: u64,
    pub orphan_owner: u64,
    /// The user looking at the workspace; their own local server follows them into every workspace.
    pub viewer: u64,
}

impl Scope {
    /// The workspace a record was made in, for background work started by someone else's request.
    pub fn of(user_id: u64, workspace_id: Option<u64>) -> Self {
        Self {
            workspace_id: workspace_id.unwrap_or_default(),
            orphan_owner: user_id,
            viewer: user_id,
        }
    }
}

/// A filter for rows of `$model` that `$scope` can see. `$model` needs `workspace_id` and `user_id`.
#[macro_export]
macro_rules! in_workspace {
    ($model:ident, $scope:expr) => {{
        let scope: $crate::models::Scope = $scope;
        $model::workspace_id.eq(scope.workspace_id)
            | ($model::workspace_id.is_null() & $model::user_id.eq(scope.orphan_owner))
    }};
}

/// A filter for the servers `$scope` can see: the workspace's own, plus the viewer's local server,
/// which is the panel's host and stays available in every workspace they belong to.
#[macro_export]
macro_rules! workspace_servers {
    ($scope:expr) => {{
        let scope: $crate::models::Scope = $scope;
        $crate::in_workspace!(Server, scope) | (Server::is_local.eq(Some(true)) & Server::user_id.eq(scope.viewer))
    }};
}

/// Whether `user` may use a resource its owner made in `workspace_id`: their own, or one in the
/// workspace they are working in.
pub fn can_use(user: &User, owner_id: u64, workspace_id: Option<u64>) -> bool {
    user.id == owner_id || (workspace_id.is_some() && workspace_id == user.active_workspace_id)
}
