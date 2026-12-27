use app::events::WorkspaceRevoked;
use app::models::{User, Workspace, WorkspaceMember, WorkspaceRole};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

fn database_sessions_app() -> Application {
    app::testing::configure()
        .with_envs([("SESSION_DRIVER", "database")])
        .create()
}

/// A browser signed in with "remember me", so it holds both cookies that could keep it in.
async fn sign_in(app: &Application, user: &User) -> TestResponse {
    let login = app
        .post("/login")
        .json(&json!({ "email": user.email, "password": "password123", "remember": true }))
        .await;
    login.assert_redirect();
    app.get("/overview").with_cookies_from(&login).await.assert_ok();

    login
}

fn revoked_payload(broadcasts: &laravel::broadcast::BroadcastFake, user: &User) -> serde_json::Value {
    let channel = format!("private-user.{}", user.id);
    broadcasts
        .broadcast_named("workspace.revoked")
        .iter()
        .find(|record| record.channels.contains(&channel))
        .expect("workspace.revoked for the user")
        .payload
        .clone()
}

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
    assert_eq!(revoked_payload(&broadcasts, &member)["signed_out"], true);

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

#[laravel::test(app = database_sessions_app)]
async fn a_removed_member_is_signed_out_everywhere(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let own = Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    let membership = join(&team, &member).await?;
    let laptop = sign_in(&app, &member).await;
    let phone = sign_in(&app, &member).await;
    let admin = sign_in(&app, &owner).await;

    app.delete(format!("/workspace-members/{}", membership.id))
        .with_cookies_from(&admin)
        .await
        .assert_redirect();

    app.assert_database_missing("sessions", json!({ "user_id": member.id }))
        .await;
    for device in [&laptop, &phone] {
        app.get("/overview")
            .with_cookies_from(device)
            .await
            .assert_redirect_to("/login");
    }
    app.get("/overview").with_cookies_from(&admin).await.assert_ok();

    // Only access to the removed workspace is lost; the account can sign back in.
    let again = sign_in(&app, &member).await;
    app.get("/overview")
        .with_cookies_from(&again)
        .await
        .assert_inertia()
        .equals("auth.workspaces.active.id", own.id);

    Ok(())
}

#[laravel::test(app = database_sessions_app)]
async fn removal_from_a_workspace_not_in_use_still_signs_the_member_out(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let own = Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    let membership = join(&team, &member).await?;
    own.switch_to(&fresh(&member).await?).await?;
    let browser = sign_in(&app, &member).await;
    let broadcasts = laravel::broadcast::fake();

    app.delete(format!("/workspace-members/{}", membership.id))
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_redirect();

    assert_eq!(fresh(&member).await?.active_workspace_id, Some(own.id));
    assert_eq!(revoked_payload(&broadcasts, &member)["signed_out"], true);
    app.get("/overview")
        .with_cookies_from(&browser)
        .await
        .assert_redirect_to("/login");

    Ok(())
}

#[laravel::test(app = database_sessions_app)]
async fn leaving_a_workspace_keeps_the_member_signed_in(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    let membership = join(&team, &member).await?;
    let browser = sign_in(&app, &member).await;
    let broadcasts = laravel::broadcast::fake();

    app.delete(format!("/workspace-members/{}", membership.id))
        .with_cookies_from(&browser)
        .await
        .assert_redirect_to("/overview");

    assert_eq!(revoked_payload(&broadcasts, &member)["signed_out"], false);
    app.get("/overview").with_cookies_from(&browser).await.assert_ok();

    Ok(())
}

#[laravel::test(app = database_sessions_app)]
async fn deleting_a_workspace_signs_nobody_out(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    Workspace::open(&owner, "Home", true).await?;
    let member = user("member@example.com").await?;
    Workspace::open(&member, "Own", true).await?;
    let team = team(&owner).await?;
    join(&team, &member).await?;
    let admin = sign_in(&app, &owner).await;
    let browser = sign_in(&app, &member).await;
    let broadcasts = laravel::broadcast::fake();

    app.delete(format!("/workspaces/{}", team.id))
        .with_cookies_from(&admin)
        .await
        .assert_redirect_to("/overview");

    assert_eq!(revoked_payload(&broadcasts, &member)["signed_out"], false);
    for device in [&admin, &browser] {
        app.get("/overview").with_cookies_from(device).await.assert_ok();
    }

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
    Workspace::open(&owner, "Home", true).await?;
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
