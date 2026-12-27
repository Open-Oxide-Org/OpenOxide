use app::models::{
    AuditLog, InvitationStatus, Project, Server, User, Workspace, WorkspaceInvitation, WorkspaceMember, WorkspaceRole,
};
use laravel::http::client::Attachment;
use laravel::model::{create, update};
use laravel::storage;
use laravel::testing::prelude::*;
use serde_json::json;

#[path = "../database/migrations/2026_12_27_000100_keep_one_starred_workspace_per_user.rs"]
mod keep_one_star;

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Worker",
        email: email,
        password: "password123",
    })
    .await
}

async fn fresh(user: &User) -> laravel::Result<User> {
    Ok(User::find(user.id).await?.expect("user"))
}

async fn project(user: &User, name: &str, workspace_id: Option<u64>) -> laravel::Result<Project> {
    create!(Project {
        user_id: user.id,
        workspace_id: workspace_id,
        name: name,
        slug: name,
    })
    .await
}

#[laravel::test]
async fn existing_records_belong_to_a_personal_workspace(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    project(&owner, "legacy", None).await?;

    app.get("/projects")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .has_count("projects", 1)
        .equals("projects.0.name", "legacy")
        .equals("auth.workspaces.active.is_personal", true)
        .equals("auth.workspaces.active.role", "owner");

    let workspace = Workspace::active(&User::find(owner.id).await?.unwrap()).await?;
    assert!(workspace.workspace.is_personal);
    assert_eq!(
        Project::query().first().await?.unwrap().workspace_id,
        Some(workspace.id())
    );

    Ok(())
}

#[laravel::test]
async fn switching_workspaces_scopes_projects(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    project(&owner, "personal-app", None).await?;

    app.post("/workspaces")
        .acting_as(&fresh(&owner).await?)
        .form([("name", "Client Co")])
        .await
        .assert_redirect_to("/overview");

    app.get("/projects")
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_inertia()
        .has_count("projects", 0)
        .equals("auth.workspaces.active.name", "Client Co");

    app.post("/projects")
        .acting_as(&fresh(&owner).await?)
        .json(json!({ "name": "client-app" }))
        .await
        .assert_redirect_to("/projects");

    app.get("/projects")
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_inertia()
        .has_count("projects", 1)
        .equals("projects.0.name", "client-app");

    let personal = Workspace::for_user(owner.id)
        .await?
        .into_iter()
        .find(|(workspace, ..)| workspace.is_personal)
        .expect("personal workspace")
        .0;
    app.put("/active-workspace")
        .acting_as(&fresh(&owner).await?)
        .form([("workspace_id", personal.id.to_string())])
        .await
        .assert_redirect_to("/overview");

    app.get("/projects")
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_inertia()
        .has_count("projects", 1)
        .equals("projects.0.name", "personal-app");

    Ok(())
}

#[laravel::test]
async fn cannot_switch_to_a_workspace_you_do_not_belong_to(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let stranger = user("stranger@example.com").await?;
    let theirs = Workspace::active(&owner).await?;

    app.put("/active-workspace")
        .acting_as(&stranger)
        .form([("workspace_id", theirs.id().to_string())])
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn personal_and_non_empty_workspaces_cannot_be_deleted(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let personal = Workspace::active(&owner).await?;

    app.delete(format!("/workspaces/{}", personal.id()))
        .acting_as(&owner)
        .await
        .assert_redirect();
    assert!(Workspace::find(personal.id()).await?.is_some());

    let extra = Workspace::open(&owner, "Extra", false).await?;
    project(&owner, "kept", Some(extra.id)).await?;
    app.delete(format!("/workspaces/{}", extra.id))
        .acting_as(&owner)
        .await
        .assert_redirect();
    assert!(Workspace::find(extra.id).await?.is_some());

    Project::query().delete().await?;
    app.delete(format!("/workspaces/{}", extra.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/overview");
    assert!(Workspace::find(extra.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn invited_user_joins_and_sees_shared_resources(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let invitee = user("invitee@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    team.switch_to(&owner).await?;
    project(&owner, "shared", Some(team.id)).await?;

    app.post("/workspace-invitations")
        .acting_as(&User::find(owner.id).await?.unwrap())
        .form([("email", "Invitee@Example.com"), ("role", "member")])
        .await
        .assert_redirect();
    let invitation = WorkspaceInvitation::query().first().await?.expect("invitation");
    assert_eq!(invitation.email, "invitee@example.com");
    assert_eq!(invitation.status, InvitationStatus::Pending);

    app.post(format!("/invitations/{}", invitation.token))
        .acting_as(&owner)
        .await
        .assert_not_found();

    app.post(format!("/invitations/{}", invitation.token))
        .acting_as(&invitee)
        .await
        .assert_redirect_to("/overview");

    let membership = WorkspaceMember::query()
        .filter(WorkspaceMember::user_id.eq(invitee.id) & WorkspaceMember::workspace_id.eq(team.id))
        .first()
        .await?
        .expect("membership");
    assert_eq!(membership.role, WorkspaceRole::Member);

    app.get("/projects")
        .acting_as(&User::find(invitee.id).await?.unwrap())
        .await
        .assert_inertia()
        .has_count("projects", 1)
        .equals("projects.0.name", "shared");

    app.post(format!("/invitations/{}", invitation.token))
        .acting_as(&invitee)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn members_cannot_manage_the_workspace(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    create!(WorkspaceMember {
        workspace_id: team.id,
        user_id: member.id,
        role: WorkspaceRole::Member,
    })
    .await?;
    team.switch_to(&member).await?;
    let member = User::find(member.id).await?.unwrap();

    app.post("/workspace-invitations")
        .acting_as(&member)
        .form([("email", "x@example.com"), ("role", "member")])
        .await
        .assert_forbidden();
    app.patch(format!("/workspaces/{}", team.id))
        .acting_as(&member)
        .form([("name", "Mine now")])
        .await
        .assert_forbidden();
    app.post("/workspace-invitations")
        .acting_as(&owner)
        .form([("email", "x@example.com"), ("role", "member")])
        .await
        .assert_redirect();
    app.get("/settings/invitations")
        .acting_as(&member)
        .await
        .assert_redirect_to("/settings/members");
    app.get("/settings/members")
        .acting_as(&member)
        .await
        .assert_inertia()
        .component("settings/Members")
        .has_count("workspaceSettings.members", 2)
        .has_count("workspaceSettings.invitations", 0);
    app.get("/settings/members")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .has_count("workspaceSettings.invitations", 1);

    app.patch(format!("/workspaces/{}", team.id))
        .acting_as(&owner)
        .form([("name", "Renamed")])
        .await
        .assert_redirect();
    assert_eq!(Workspace::find(team.id).await?.unwrap().name, "Renamed");

    Ok(())
}

#[laravel::test]
async fn owner_manages_member_roles_and_removal(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    team.switch_to(&owner).await?;
    let owner = User::find(owner.id).await?.unwrap();
    let membership = create!(WorkspaceMember {
        workspace_id: team.id,
        user_id: member.id,
        role: WorkspaceRole::Member,
    })
    .await?;
    team.switch_to(&member).await?;

    app.patch(format!("/workspace-members/{}", membership.id))
        .acting_as(&owner)
        .form([("role", "admin")])
        .await
        .assert_redirect();
    assert_eq!(
        WorkspaceMember::find(membership.id).await?.unwrap().role,
        WorkspaceRole::Admin
    );

    app.delete(format!("/workspace-members/{}", membership.id))
        .acting_as(&owner)
        .await
        .assert_redirect();
    assert!(WorkspaceMember::find(membership.id).await?.is_none());
    assert_eq!(User::find(member.id).await?.unwrap().active_workspace_id, None);

    let owner_membership = WorkspaceMember::query()
        .filter(WorkspaceMember::user_id.eq(owner.id) & WorkspaceMember::workspace_id.eq(team.id))
        .first()
        .await?
        .unwrap();
    app.delete(format!("/workspace-members/{}", owner_membership.id))
        .acting_as(&owner)
        .await
        .assert_redirect();
    assert!(WorkspaceMember::find(owner_membership.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn registration_opens_a_personal_workspace(app: Application) -> laravel::Result<()> {
    let created = User::register("First", "first@example.com", &"password123".into()).await?;

    let workspaces = Workspace::for_user(created.id).await?;
    assert_eq!(workspaces.len(), 1);
    assert!(workspaces[0].0.is_personal);
    assert_eq!(workspaces[0].1, WorkspaceRole::Owner);
    let _ = app;

    Ok(())
}

async fn team_with_member(owner: &User, member: &User, role: WorkspaceRole) -> laravel::Result<Workspace> {
    let team = Workspace::open(owner, "Team", false).await?;
    create!(WorkspaceMember {
        workspace_id: team.id,
        user_id: member.id,
        role: role,
    })
    .await?;
    team.switch_to(member).await?;

    Ok(team)
}

#[laravel::test]
async fn admins_and_owners_set_and_remove_the_workspace_photo(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("local")?;
    let owner = user("owner@example.com").await?;
    let admin = user("admin@example.com").await?;
    let team = team_with_member(&owner, &admin, WorkspaceRole::Admin).await?;
    let admin = fresh(&admin).await?;

    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&admin)
        .attach("photo", Attachment::fake_image("logo.png", 64, 64))
        .await
        .assert_redirect();
    let first = Workspace::find(team.id).await?.unwrap().photo_path.expect("photo path");
    assert!(first.starts_with("workspace-photos/") && first.ends_with(".png"));
    disk.assert_exists(&first).await;

    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&owner)
        .attach("photo", Attachment::fake_image("again.png", 32, 32))
        .await
        .assert_redirect();
    let second = Workspace::find(team.id).await?.unwrap().photo_path.expect("photo path");
    assert_ne!(first, second);
    disk.assert_missing(&first).await;

    app.get(format!("/workspaces/{}/photo", team.id))
        .acting_as(&admin)
        .await
        .assert_ok();

    app.delete(format!("/workspaces/{}/photo", team.id))
        .acting_as(&admin)
        .await
        .assert_redirect();
    assert_eq!(Workspace::find(team.id).await?.unwrap().photo_path, None);
    disk.assert_missing(&second).await;

    Ok(())
}

#[laravel::test]
async fn members_cannot_change_the_workspace_photo(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("local")?;
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let team = team_with_member(&owner, &member, WorkspaceRole::Member).await?;
    let member = fresh(&member).await?;

    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&owner)
        .attach("photo", Attachment::fake_image("logo.png", 64, 64))
        .await
        .assert_redirect();
    let path = Workspace::find(team.id).await?.unwrap().photo_path.expect("photo path");

    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&member)
        .attach("photo", Attachment::fake_image("mine.png", 64, 64))
        .await
        .assert_forbidden();
    app.delete(format!("/workspaces/{}/photo", team.id))
        .acting_as(&member)
        .await
        .assert_forbidden();
    assert_eq!(Workspace::find(team.id).await?.unwrap().photo_path, Some(path.clone()));
    disk.assert_exists(&path).await;

    app.get(format!("/workspaces/{}/photo", team.id))
        .acting_as(&member)
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn photo_must_be_a_small_image_and_is_private_to_members(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let owner = user("owner@example.com").await?;
    let outsider = user("outsider@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;

    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&owner)
        .attach("photo", Attachment::fake("notes.pdf", 10))
        .await
        .assert_invalid(&["photo"]);
    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&owner)
        .attach(
            "photo",
            Attachment::from_data(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(), "x.svg"),
        )
        .await
        .assert_invalid(&["photo"]);
    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&owner)
        .attach("photo", Attachment::fake("huge.png", 3_000))
        .await
        .assert_invalid(&["photo"]);
    assert_eq!(Workspace::find(team.id).await?.unwrap().photo_path, None);

    app.get(format!("/workspaces/{}/photo", team.id))
        .acting_as(&owner)
        .await
        .assert_not_found();
    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&outsider)
        .attach("photo", Attachment::fake_image("logo.png", 64, 64))
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn shared_props_carry_the_photo_url_and_settings_on_demand(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let owner = user("owner@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    team.switch_to(&owner).await?;
    let owner = fresh(&owner).await?;

    app.post(format!("/workspaces/{}/photo", team.id))
        .acting_as(&owner)
        .attach("photo", Attachment::fake_image("logo.png", 64, 64))
        .await
        .assert_redirect();

    let url = Workspace::find(team.id).await?.unwrap().photo_url().expect("photo url");
    app.get("/workspace").acting_as(&owner).await.assert_not_found();

    app.get("/projects")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("auth.workspaces.active.photo_url", url.as_str())
        .missing("workspaceSettings")
        .reload_only(&["workspaceSettings"])
        .await
        .has_count("workspaceSettings.members", 1);

    app.get("/settings/members")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .component("settings/Members")
        .has_count("workspaceSettings.invitations", 0);

    Ok(())
}

#[laravel::test]
async fn members_star_workspaces_to_pin_them_to_the_top(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let teammate = user("teammate@example.com").await?;
    let personal = Workspace::active(&owner).await?;
    let team = team_with_member(&owner, &teammate, WorkspaceRole::Member).await?;
    let owner = fresh(&owner).await?;

    app.get("/projects")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .equals("auth.workspaces.all.0.id", personal.id() as i64)
        .equals("auth.workspaces.all.0.starred", false);

    app.put(format!("/workspaces/{}/star", team.id))
        .acting_as(&owner)
        .json(json!({ "starred": true }))
        .await
        .assert_redirect();

    app.get("/projects")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .equals("auth.workspaces.all.0.id", team.id as i64)
        .equals("auth.workspaces.all.0.starred", true)
        .equals("auth.workspaces.all.1.id", personal.id() as i64)
        .equals("auth.workspaces.all.1.starred", false);

    app.put(format!("/workspaces/{}/star", team.id))
        .acting_as(&owner)
        .json(json!({ "starred": false }))
        .await
        .assert_redirect();

    app.get("/projects")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .equals("auth.workspaces.all.0.id", personal.id() as i64);

    Ok(())
}

#[laravel::test]
async fn stars_are_private_to_each_member(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let teammate = user("teammate@example.com").await?;
    let team = team_with_member(&owner, &teammate, WorkspaceRole::Member).await?;

    app.put(format!("/workspaces/{}/star", team.id))
        .acting_as(&fresh(&teammate).await?)
        .json(json!({ "starred": true }))
        .await
        .assert_redirect();

    let stars = |user_id: u64| async move {
        Workspace::for_user(user_id).await.map(|all| {
            all.into_iter()
                .find(|(w, ..)| w.id == team.id)
                .map(|(_, _, starred)| starred)
        })
    };
    assert_eq!(stars(teammate.id).await?, Some(true));
    assert_eq!(stars(owner.id).await?, Some(false));

    Ok(())
}

#[laravel::test]
async fn non_members_cannot_star_a_workspace(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let stranger = user("stranger@example.com").await?;
    let theirs = Workspace::active(&owner).await?;

    app.put(format!("/workspaces/{}/star", theirs.id()))
        .acting_as(&stranger)
        .json(json!({ "starred": true }))
        .await
        .assert_not_found();
    app.put("/workspaces/999999/star")
        .acting_as(&stranger)
        .json(json!({ "starred": true }))
        .await
        .assert_not_found();

    assert!(!Workspace::for_user(owner.id).await?[0].2);

    Ok(())
}

async fn starred_ids(user: &User) -> laravel::Result<Vec<u64>> {
    Ok(Workspace::for_user(user.id)
        .await?
        .into_iter()
        .filter_map(|(workspace, _, starred)| starred.then_some(workspace.id))
        .collect())
}

#[laravel::test]
async fn starring_a_workspace_takes_the_star_off_the_users_other_one(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let teammate = user("teammate@example.com").await?;
    let first = team_with_member(&owner, &teammate, WorkspaceRole::Member).await?;
    let second = Workspace::open(&owner, "Second", false).await?;

    for (member, workspace) in [(&teammate, &first), (&owner, &first), (&owner, &second)] {
        app.put(format!("/workspaces/{}/star", workspace.id))
            .acting_as(&fresh(member).await?)
            .json(json!({ "starred": true }))
            .await
            .assert_redirect();
    }

    assert_eq!(starred_ids(&owner).await?, [second.id]);
    assert_eq!(starred_ids(&teammate).await?, [first.id]);

    // Unstarring one that holds no star leaves the starred one alone.
    app.put(format!("/workspaces/{}/star", first.id))
        .acting_as(&fresh(&owner).await?)
        .json(json!({ "starred": false }))
        .await
        .assert_redirect();
    assert_eq!(starred_ids(&owner).await?, [second.id]);

    Ok(())
}

#[laravel::test]
async fn the_migration_keeps_only_the_latest_star_of_each_user(_app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let other = user("other@example.com").await?;
    Workspace::open(&owner, "First", false).await?;
    let latest = Workspace::open(&owner, "Second", false).await?;
    let theirs = Workspace::open(&other, "Theirs", false).await?;
    update!(WorkspaceMember::query() { starred: true }).await?;

    laravel::db::transaction(async |tx| keep_one_star::migrate(tx).await).await?;

    assert_eq!(starred_ids(&owner).await?, [latest.id]);
    assert_eq!(starred_ids(&other).await?, [theirs.id]);

    Ok(())
}

#[laravel::test]
async fn the_only_workspace_of_its_owner_cannot_be_deleted(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let only = Workspace::open(&owner, "Only", false).await?;
    only.switch_to(&owner).await?;

    app.delete(format!("/workspaces/{}", only.id))
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_redirect();

    assert!(Workspace::find(only.id).await?.is_some());
    assert_eq!(fresh(&owner).await?.active_workspace_id, Some(only.id));

    Ok(())
}

async fn server(
    user: &User,
    name: &str,
    host: &str,
    workspace_id: Option<u64>,
    is_local: bool,
) -> laravel::Result<Server> {
    create!(Server {
        user_id: user.id,
        workspace_id: workspace_id,
        is_local: is_local.then_some(true),
        name: name,
        host: host,
    })
    .await
}

#[laravel::test]
async fn localhost_follows_its_owner_across_workspaces_while_remote_servers_stay_isolated(
    app: Application,
) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let personal = Workspace::active(&owner).await?;
    server(&owner, "localhost", "127.0.0.1", None, true).await?;
    server(&owner, "personal-remote", "10.0.0.1", Some(personal.id()), false).await?;
    let client = Workspace::open(&owner, "Client Co", false).await?;
    server(&owner, "client-remote", "10.0.0.2", Some(client.id), false).await?;

    for path in ["/swarm", "/infra"] {
        app.get(path)
            .acting_as(&fresh(&owner).await?)
            .await
            .assert_inertia()
            .has_count("servers", 2)
            .equals("servers.0.name", "localhost")
            .equals("servers.1.name", "personal-remote");
    }

    client.switch_to(&owner).await?;
    for path in ["/swarm", "/infra"] {
        app.get(path)
            .acting_as(&fresh(&owner).await?)
            .await
            .assert_inertia()
            .has_count("servers", 2)
            .equals("servers.0.name", "localhost")
            .equals("servers.1.name", "client-remote");
    }
    app.get("/servers")
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_inertia()
        .has_count("servers", 2);

    Ok(())
}

#[laravel::test]
async fn another_members_localhost_and_workspace_servers_stay_private(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let team = team_with_member(&owner, &member, WorkspaceRole::Member).await?;
    server(&owner, "localhost", "127.0.0.1", None, true).await?;
    server(&owner, "team-remote", "10.0.0.3", Some(team.id), false).await?;

    app.get("/swarm")
        .acting_as(&fresh(&member).await?)
        .await
        .assert_inertia()
        .has_count("servers", 1)
        .equals("servers.0.name", "team-remote");

    Ok(())
}

async fn invite(workspace: &Workspace, inviter: &User, email: &str) -> laravel::Result<WorkspaceInvitation> {
    WorkspaceInvitation::issue(workspace, inviter, email, WorkspaceRole::Member).await
}

fn new_account(email: &str) -> serde_json::Value {
    json!({
        "name": "New Person",
        "email": email,
        "password": "password123",
        "password_confirmation": "password123",
    })
}

async fn audited(action: &str) -> laravel::Result<Vec<AuditLog>> {
    AuditLog::query().filter(AuditLog::action.eq(action)).get().await
}

#[laravel::test]
async fn an_invitation_opens_without_signing_in(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let invitee = user("invitee@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let known = invite(&team, &owner, &invitee.email).await?;
    let unknown = invite(&team, &owner, "new@example.com").await?;

    app.get(format!("/invitations/{}", unknown.token))
        .await
        .assert_ok()
        .assert_inertia()
        .component("AcceptInvitation")
        .equals("invitation.workspace_name", "Team")
        .equals("invitation.role", "member")
        .equals("invitation.email", "new@example.com")
        .equals("invitation.step", "create_account");
    app.get(format!("/invitations/{}", known.token))
        .await
        .assert_ok()
        .assert_inertia()
        .equals("invitation.step", "sign_in");
    app.get(format!("/invitations/{}", known.token))
        .acting_as(&invitee)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("invitation.step", "accept");
    app.get(format!("/invitations/{}", known.token))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("invitation.step", "switch_account");

    Ok(())
}

#[laravel::test]
async fn a_new_person_creates_an_account_and_joins(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let invitation = invite(&team, &owner, "new@example.com").await?;
    let url = format!("/invitations/{}/account", invitation.token);

    app.post(&url)
        .json(new_account("someone-else@example.com"))
        .await
        .assert_invalid(&["email"]);
    assert_eq!(User::query().count().await?, 1);

    let joined = app.post(&url).json(new_account("new@example.com")).await;
    joined.assert_redirect_to("/overview");
    let member = User::query()
        .filter(User::email.eq("new@example.com"))
        .first()
        .await?
        .expect("account");
    app.get("/projects")
        .with_cookies_from(&joined)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("auth.user.id", member.id as i64)
        .equals("auth.workspaces.active.id", team.id as i64)
        .equals("auth.workspaces.active.role", "member");
    assert!(!member.is_panel_admin().await?);
    assert_eq!(
        WorkspaceInvitation::find(invitation.id).await?.unwrap().status,
        InvitationStatus::Accepted
    );
    assert_eq!(
        audited("workspace.invitation_accepted").await?[0].workspace_id,
        Some(team.id)
    );

    app.post(&url)
        .json(new_account("new@example.com"))
        .await
        .assert_client_error();
    app.post("/register")
        .json(new_account("walk-in@example.com"))
        .await
        .assert_forbidden();
    assert_eq!(User::query().count().await?, 2);

    Ok(())
}

#[laravel::test]
async fn closed_invitations_neither_open_nor_register(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let mut revoked = invite(&team, &owner, "revoked@example.com").await?;
    update!(revoked {
        status: InvitationStatus::Revoked,
    })
    .await?;
    let expired = invite(&team, &owner, "expired@example.com").await?;
    app.travel(8.days());

    for (token, email, reason) in [
        (revoked.token.as_str(), "revoked@example.com", "revoked"),
        (expired.token.as_str(), "expired@example.com", "expired"),
        ("unknown-token", "unknown@example.com", "invalid"),
    ] {
        app.get(format!("/invitations/{token}"))
            .await
            .assert_not_found()
            .assert_inertia()
            .component("InvitationClosed")
            .equals("reason", reason);
        app.post(format!("/invitations/{token}/account"))
            .json(new_account(email))
            .await
            .assert_not_found();
    }
    assert_eq!(User::query().count().await?, 1);

    Ok(())
}

#[laravel::test]
async fn an_existing_person_signs_in_from_the_invitation_and_returns_to_it(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let invitee = user("invitee@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let invitation = invite(&team, &owner, &invitee.email).await?;
    let page = format!("/invitations/{}", invitation.token);

    app.post(format!("{page}/session"))
        .json(json!({ "password": "wrong-password" }))
        .await
        .assert_invalid(&["email"]);
    let signed_in = app
        .post(format!("{page}/session"))
        .json(json!({ "password": "password123" }))
        .await;
    signed_in.assert_redirect_to(&page);
    signed_in.assert_authenticated_as(&invitee);

    app.delete(format!("{page}/session"))
        .acting_as(&owner)
        .await
        .assert_redirect_to(&page)
        .assert_guest();
    assert_eq!(team.role_of(invitee.id).await?, None);

    Ok(())
}

#[laravel::test]
async fn expired_invitations_stay_listed_and_can_be_renewed(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    team.switch_to(&owner).await?;
    let owner = fresh(&owner).await?;
    let invitation = invite(&team, &owner, "late@example.com").await?;
    app.travel(8.days());

    app.get("/settings/members")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .has_count("workspaceSettings.invitations", 1)
        .equals("workspaceSettings.invitations.0.email", "late@example.com");

    app.post(format!("/workspace-invitations/{}/renewals", invitation.id))
        .acting_as(&owner)
        .await
        .assert_redirect()
        .assert_session_has("status", "Invitation renewed.");
    let renewed = WorkspaceInvitation::find(invitation.id).await?.unwrap();
    assert!(renewed.is_open());
    assert_eq!((renewed.token, renewed.role), (invitation.token, invitation.role));

    Ok(())
}

#[laravel::test]
async fn a_duplicate_pending_invitation_is_refused_and_keeps_its_role(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    team.switch_to(&owner).await?;
    let owner = fresh(&owner).await?;
    invite(&team, &owner, "twice@example.com").await?;

    app.post("/workspace-invitations")
        .acting_as(&owner)
        .header("accept", "application/json")
        .json(json!({ "email": "Twice@example.com", "role": "admin" }))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[("email", "An invitation for this email is already pending.")]);
    let invitations = WorkspaceInvitation::query().get().await?;
    assert_eq!(invitations.len(), 1);
    assert_eq!(invitations[0].role, WorkspaceRole::Member);

    Ok(())
}

#[laravel::test]
async fn admins_cannot_change_an_admins_invitation(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let admin = user("admin@example.com").await?;
    let team = team_with_member(&owner, &admin, WorkspaceRole::Admin).await?;
    let admin = fresh(&admin).await?;
    let invitation = WorkspaceInvitation::issue(&team, &owner, "boss@example.com", WorkspaceRole::Admin).await?;

    app.post("/workspace-invitations")
        .acting_as(&admin)
        .form([("email", "boss@example.com"), ("role", "member")])
        .await
        .assert_forbidden();
    app.post(format!("/workspace-invitations/{}/renewals", invitation.id))
        .acting_as(&admin)
        .await
        .assert_forbidden();
    app.delete(format!("/workspace-invitations/{}", invitation.id))
        .acting_as(&admin)
        .await
        .assert_forbidden();
    let kept = WorkspaceInvitation::find(invitation.id).await?.unwrap();
    assert_eq!(
        (kept.role, kept.status),
        (WorkspaceRole::Admin, InvitationStatus::Pending)
    );

    Ok(())
}

#[laravel::test]
async fn accepting_and_revoking_invitations_are_audited(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let invitee = user("invitee@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    team.switch_to(&owner).await?;
    let owner = fresh(&owner).await?;
    let accepted = invite(&team, &owner, &invitee.email).await?;
    let revoked = invite(&team, &owner, "revoked@example.com").await?;

    app.post(format!("/invitations/{}", accepted.token))
        .acting_as(&invitee)
        .await
        .assert_redirect_to("/overview");
    app.delete(format!("/workspace-invitations/{}", revoked.id))
        .acting_as(&owner)
        .await
        .assert_redirect();

    let accepts = audited("workspace.invitation_accepted").await?;
    assert_eq!(accepts.len(), 1);
    assert_eq!(
        (accepts[0].user_id, accepts[0].workspace_id),
        (Some(invitee.id), Some(team.id))
    );
    let revokes = audited("workspace.invitation_revoked").await?;
    assert_eq!(revokes.len(), 1);
    assert_eq!(revokes[0].resource_name.as_deref(), Some("revoked@example.com"));

    Ok(())
}
