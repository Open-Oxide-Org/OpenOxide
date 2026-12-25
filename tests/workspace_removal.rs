use app::events::WorkspaceRevoked;
use app::models::{User, Workspace, WorkspaceMember, WorkspaceRole};
use laravel::model::create;
use laravel::testing::prelude::*;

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

async fn join(team: &Workspace, member: &User) -> laravel::Result<WorkspaceMember> {
    let membership = create!(WorkspaceMember {
        workspace_id: team.id,
        user_id: member.id,
        role: WorkspaceRole::Member,
    })
    .await?;
    team.switch_to(member).await?;

    Ok(membership)
}

async fn team(owner: &User) -> laravel::Result<Workspace> {
    let team = Workspace::open(owner, "Removed Team", false).await?;
    team.switch_to(owner).await?;

    Ok(team)
}

/// Every page the user may be on must name `expected` and never the workspace they lost.
async fn assert_sees_only(app: &Application, user: &User, lost: &Workspace, expected: u64) -> laravel::Result<()> {
    for path in ["/overview", "/projects"] {
        let response = app.get(path).acting_as(&fresh(user).await?).await;
        response
            .assert_ok()
            .assert_dont_see(&lost.name)
            .assert_inertia()
            .equals("auth.workspaces.active.id", expected)
            .has_count("auth.workspaces.all", 1);
    }

    Ok(())
}

#[laravel::test]
async fn a_removed_member_moves_to_another_of_their_workspaces(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let own = Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    let membership = join(&team, &member).await?;
    let broadcasts = laravel::broadcast::fake();

    app.delete(format!("/workspace-members/{}", membership.id))
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_redirect();

    assert_eq!(fresh(&member).await?.active_workspace_id, Some(own.id));
    broadcasts.assert_broadcasted_times::<WorkspaceRevoked>(1);
    assert_eq!(
        broadcasts.broadcast_named("workspace.revoked")[0].channels,
        [format!("private-user.{}", member.id)]
    );

    assert_sees_only(&app, &member, &team, own.id).await
}

#[laravel::test]
async fn a_member_with_no_other_workspace_is_left_with_none(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let team = team(&owner).await?;
    let membership = join(&team, &member).await?;

    app.delete(format!("/workspace-members/{}", membership.id))
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_redirect();
    assert_eq!(fresh(&member).await?.active_workspace_id, None);

    // Their next request opens a personal workspace for them.
    app.get("/overview").acting_as(&fresh(&member).await?).await.assert_ok();
    let personal = Workspace::personal_of(member.id).await?.expect("personal workspace");

    assert_sees_only(&app, &member, &team, personal.id).await
}

#[laravel::test]
async fn removal_from_a_workspace_not_in_use_only_refreshes_the_switcher(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let own = Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    let membership = join(&team, &member).await?;
    own.switch_to(&fresh(&member).await?).await?;
    let broadcasts = laravel::broadcast::fake();

    app.delete(format!("/workspace-members/{}", membership.id))
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_redirect();

    assert_eq!(fresh(&member).await?.active_workspace_id, Some(own.id));
    broadcasts.assert_not_broadcasted::<WorkspaceRevoked>();
    let channel = format!("private-user.{}", member.id);
    assert!(
        broadcasts
            .broadcast_named("dashboard.invalidated")
            .iter()
            .any(|record| record.channels.contains(&channel) && record.payload["scope"] == "settings")
    );

    Ok(())
}

#[laravel::test]
async fn a_member_who_leaves_moves_to_another_of_their_workspaces(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let own = Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    let membership = join(&team, &member).await?;

    app.delete(format!("/workspace-members/{}", membership.id))
        .acting_as(&fresh(&member).await?)
        .await
        .assert_redirect_to("/overview");

    assert_eq!(fresh(&member).await?.active_workspace_id, Some(own.id));
    assert_sees_only(&app, &member, &team, own.id).await
}

#[laravel::test]
async fn a_stale_active_workspace_is_never_shared(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let own = Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    join(&team, &member).await?.delete().await?;
    assert_eq!(fresh(&member).await?.active_workspace_id, Some(team.id));

    assert_sees_only(&app, &member, &team, own.id).await?;
    assert_eq!(fresh(&member).await?.active_workspace_id, Some(own.id));

    Ok(())
}

#[laravel::test]
async fn deleting_a_workspace_moves_its_members_elsewhere(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let own = Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    join(&team, &member).await?;
    let broadcasts = laravel::broadcast::fake();

    app.delete(format!("/workspaces/{}", team.id))
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_redirect_to("/overview");

    assert_eq!(fresh(&member).await?.active_workspace_id, Some(own.id));
    assert!(
        broadcasts
            .broadcast_named("workspace.revoked")
            .iter()
            .any(|record| record.channels == [format!("private-user.{}", member.id)])
    );
    assert_sees_only(&app, &member, &team, own.id).await
}
