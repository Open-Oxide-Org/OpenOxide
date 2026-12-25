use std::sync::{Arc, Mutex};

use app::models::{
    AuditLog, InvitationStatus, MailProvider, User, Workspace, WorkspaceInvitation, WorkspaceMember, WorkspaceRole,
};
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const RESEND: &str = "https://api.resend.com/emails";
const PASSWORD: &str = "first-password-42";

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Worker",
        email: email,
        password: "password123",
    })
    .await
}

/// `email` working in the "Acme" workspace of someone else with `role`, or as its owner.
async fn manager(email: &str, role: WorkspaceRole) -> laravel::Result<(User, Workspace)> {
    let person = user(email).await?;
    let owner = match role {
        WorkspaceRole::Owner => person.clone(),
        _ => user("acme-owner@example.com").await?,
    };
    let team = Workspace::open(&owner, "Acme", false).await?;
    team.join(&person, role).await?;

    Ok((User::find(person.id).await?.expect("user"), team))
}

async fn resend_provider(owner: &User, workspace: &Workspace) -> laravel::Result<MailProvider> {
    create!(MailProvider {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "Resend",
        kind: "resend",
        api_key_encrypted: Some("re_secret"),
        from_address: "panel@example.com",
        from_name: Some("Acme Panel"),
        to_addresses: Some("ops@example.com"),
        is_default: true,
    })
    .await
}

async fn smtp_provider(owner: &User, workspace: &Workspace, port: u16) -> laravel::Result<MailProvider> {
    create!(MailProvider {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "SMTP",
        kind: "smtp",
        smtp_host: Some("127.0.0.1"),
        smtp_port: i32::from(port),
        encryption: "none",
        from_address: "panel@example.com",
    })
    .await
}

/// A local mail server that accepts one message and keeps what the client said.
async fn mail_server() -> (u16, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = Arc::new(Mutex::new(String::new()));
    let log = received.clone();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"220 test ESMTP\r\n").await.unwrap();
        let mut in_message = false;
        while let Ok(Some(line)) = lines.next_line().await {
            log.lock().unwrap().push_str(&format!("{line}\n"));
            let reply: &[u8] = match line.as_str() {
                "." => {
                    in_message = false;
                    b"250 queued\r\n"
                }
                _ if in_message => continue,
                "DATA" => {
                    in_message = true;
                    b"354 go ahead\r\n"
                }
                _ => b"250 ok\r\n",
            };
            if write.write_all(reply).await.is_err() {
                return;
            }
        }
    });

    (port, received)
}

fn account(email: &str, role: &str) -> Value {
    json!({ "email": email, "role": role, "password": PASSWORD, "password_confirmation": PASSWORD })
}

async fn only_invitation() -> laravel::Result<WorkspaceInvitation> {
    let mut invitations = WorkspaceInvitation::query().get().await?;
    assert_eq!(invitations.len(), 1);

    Ok(invitations.remove(0))
}

#[laravel::test]
async fn an_invitation_is_emailed_through_the_chosen_resend_provider(app: Application) -> laravel::Result<()> {
    let http = client::fake().with(RESEND, json!({ "id": "1" }));
    let (admin, team) = manager("admin@example.com", WorkspaceRole::Admin).await?;
    let provider = resend_provider(&admin, &team).await?;

    let response = app
        .post("/workspace-invitations")
        .acting_as(&admin)
        .json(json!({ "email": "New@example.com", "role": "member", "mail_provider_id": provider.id }))
        .await;

    response.assert_redirect();
    assert_eq!(
        response.session("status"),
        Some(&json!("Invitation emailed to new@example.com."))
    );
    let link = format!("/invitations/{}", only_invitation().await?.token);
    http.assert_sent(|request| {
        let body: Value = request.json().unwrap();
        request.url() == RESEND
            && request.header("authorization") == Some("Bearer re_secret")
            && body["to"] == json!(["new@example.com"])
            && body["from"] == "Acme Panel <panel@example.com>"
            && body["subject"].as_str().unwrap().contains("Acme")
            && body["html"].as_str().unwrap().contains(&link)
            && body["text"].as_str().unwrap().contains(&link)
    });

    Ok(())
}

#[laravel::test]
async fn an_invitation_is_emailed_through_an_smtp_provider(app: Application) -> laravel::Result<()> {
    let (owner, team) = manager("owner@example.com", WorkspaceRole::Owner).await?;
    let (port, received) = mail_server().await;
    let provider = smtp_provider(&owner, &team, port).await?;

    let response = app
        .post("/workspace-invitations")
        .acting_as(&owner)
        .json(json!({ "email": "new@example.com", "role": "admin", "mail_provider_id": provider.id }))
        .await;

    assert_eq!(
        response.session("status"),
        Some(&json!("Invitation emailed to new@example.com."))
    );
    let received = received.lock().unwrap().clone();
    assert!(received.contains("RCPT TO:<new@example.com>"), "{received}");
    assert!(received.contains("multipart/alternative"), "{received}");
    assert!(received.contains("/invitations/"), "{received}");

    Ok(())
}

#[laravel::test]
async fn a_failed_email_keeps_the_invitation_and_its_link(app: Application) -> laravel::Result<()> {
    let _http = client::fake().with(RESEND, 403);
    let (owner, team) = manager("owner@example.com", WorkspaceRole::Owner).await?;
    let provider = resend_provider(&owner, &team).await?;

    let response = app
        .post("/workspace-invitations")
        .acting_as(&owner)
        .json(json!({ "email": "new@example.com", "role": "member", "mail_provider_id": provider.id }))
        .await;

    response.assert_redirect();
    let status = response.session("status").and_then(Value::as_str).unwrap().to_string();
    assert!(
        status.starts_with("Invitation created, but the email failed."),
        "{status}"
    );
    assert!(status.contains("HTTP 403") && !status.contains("re_secret"), "{status}");
    let invitation = only_invitation().await?;
    assert!(invitation.is_open());
    app.get(format!("/invitations/{}", invitation.token)).await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn without_a_provider_only_the_link_is_made(app: Application) -> laravel::Result<()> {
    let http = client::fake();
    let (owner, _) = manager("owner@example.com", WorkspaceRole::Owner).await?;

    let response = app
        .post("/workspace-invitations")
        .acting_as(&owner)
        .json(json!({ "email": "new@example.com", "role": "member", "mail_provider_id": null }))
        .await;

    assert_eq!(
        response.session("status"),
        Some(&json!("Invitation created. Share its link with the person."))
    );
    assert!(only_invitation().await?.is_open());
    http.assert_nothing_sent();
    app.get("/settings/members")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .has_count("workspaceSettings.mail_providers", 0);

    Ok(())
}

#[laravel::test]
async fn another_workspaces_mail_provider_is_neither_listed_nor_used(app: Application) -> laravel::Result<()> {
    let http = client::fake();
    let (owner, team) = manager("owner@example.com", WorkspaceRole::Owner).await?;
    let stranger = user("stranger@example.com").await?;
    let theirs = Workspace::open(&stranger, "Theirs", false).await?;
    // The owner's own provider, but from a workspace they are not working in now.
    let elsewhere = Workspace::open(&owner, "Elsewhere", false).await?;
    let own = resend_provider(&owner, &team).await?;

    for foreign in [
        resend_provider(&stranger, &theirs).await?,
        resend_provider(&owner, &elsewhere).await?,
    ] {
        app.post("/workspace-invitations")
            .acting_as(&owner)
            .header("accept", "application/json")
            .json(json!({ "email": "new@example.com", "role": "member", "mail_provider_id": foreign.id }))
            .await
            .assert_unprocessable()
            .assert_invalid(&["mail_provider_id"]);
    }

    http.assert_nothing_sent();
    assert_eq!(WorkspaceInvitation::query().count().await?, 0);
    app.get("/settings/members")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .has_count("workspaceSettings.mail_providers", 1)
        .equals("workspaceSettings.mail_providers.0.id", own.id)
        .missing("workspaceSettings.mail_providers.0.api_key_encrypted");

    Ok(())
}

#[laravel::test]
async fn a_created_user_belongs_to_the_workspace_and_can_sign_in(app: Application) -> laravel::Result<()> {
    let (admin, team) = manager("admin@example.com", WorkspaceRole::Admin).await?;
    let pending = WorkspaceInvitation::issue(&team, &admin, "jane.doe@example.com", WorkspaceRole::Member).await?;

    let response = app
        .post("/workspace-accounts")
        .acting_as(&admin)
        .json(account("Jane.Doe@example.com", "member"))
        .await;

    response.assert_redirect();
    let status = response.session("status").and_then(Value::as_str).unwrap();
    assert!(status.starts_with("User created.") && !status.contains(PASSWORD));

    let created = User::query()
        .filter(User::email.eq("jane.doe@example.com"))
        .first()
        .await?
        .expect("the new user");
    assert_eq!(created.name, "jane.doe");
    assert_eq!(created.active_workspace_id, Some(team.id));
    assert_eq!(team.role_of(created.id).await?, Some(WorkspaceRole::Member));
    let pending = WorkspaceInvitation::find(pending.id).await?.unwrap();
    assert_eq!(pending.status, InvitationStatus::Revoked);

    let logs = AuditLog::query()
        .filter(AuditLog::action.eq("workspace.member_created"))
        .get()
        .await?;
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].resource_name.as_deref(), Some("jane.doe@example.com"));
    assert!(!serde_json::to_string(&logs)?.contains(PASSWORD));

    app.post("/logout").acting_as(&admin).await;
    app.post("/login")
        .form([("email", "jane.doe@example.com"), ("password", PASSWORD)])
        .await
        .assert_redirect_to("/overview");

    Ok(())
}

#[laravel::test]
async fn an_existing_account_is_refused_and_left_unchanged(app: Application) -> laravel::Result<()> {
    let (owner, team) = manager("owner@example.com", WorkspaceRole::Owner).await?;
    let existing = user("taken@example.com").await?;

    app.post("/workspace-accounts")
        .acting_as(&owner)
        .header("accept", "application/json")
        .json(account("Taken@example.com", "member"))
        .await
        .assert_unprocessable()
        .assert_invalid_messages(&[(
            "email",
            "This email already has an account. Send an invitation instead.",
        )]);

    let kept = User::find(existing.id).await?.unwrap();
    assert_eq!(serde_json::to_value(&kept)?, serde_json::to_value(&existing)?);
    assert_eq!(team.role_of(existing.id).await?, None);
    app.post("/login")
        .form([("email", "taken@example.com"), ("password", "password123")])
        .await
        .assert_redirect_to("/overview");

    Ok(())
}

#[laravel::test]
async fn a_weak_or_unconfirmed_password_creates_nobody(app: Application) -> laravel::Result<()> {
    let (owner, _) = manager("owner@example.com", WorkspaceRole::Owner).await?;
    let before = User::query().count().await?;

    for (password, confirmation) in [("short", "short"), (PASSWORD, "something-else"), ("", "")] {
        let response = app
            .post("/workspace-accounts")
            .acting_as(&owner)
            .header("accept", "application/json")
            .json(json!({
                "email": "new@example.com",
                "role": "member",
                "password": password,
                "password_confirmation": confirmation,
            }))
            .await;
        response.assert_unprocessable().assert_invalid(&["password"]);
        assert!(!response.text().contains(PASSWORD));
    }
    assert_eq!(User::query().count().await?, before);

    Ok(())
}

#[laravel::test]
async fn members_can_neither_email_invitations_nor_create_users(app: Application) -> laravel::Result<()> {
    let http = client::fake();
    let (member, team) = manager("member@example.com", WorkspaceRole::Member).await?;
    let provider = resend_provider(&member, &team).await?;

    app.post("/workspace-invitations")
        .acting_as(&member)
        .json(json!({ "email": "new@example.com", "role": "member", "mail_provider_id": provider.id }))
        .await
        .assert_forbidden();
    app.post("/workspace-accounts")
        .acting_as(&member)
        .json(account("new@example.com", "member"))
        .await
        .assert_forbidden();

    http.assert_nothing_sent();
    assert_eq!(WorkspaceInvitation::query().count().await?, 0);
    assert!(!User::query().filter(User::email.eq("new@example.com")).exists().await?);
    app.get("/settings/members")
        .acting_as(&member)
        .await
        .assert_inertia()
        .has_count("workspaceSettings.mail_providers", 0);

    Ok(())
}

#[laravel::test]
async fn signed_out_visitors_cannot_create_users(app: Application) -> laravel::Result<()> {
    user("owner@example.com").await?;

    app.post("/workspace-accounts")
        .form([("email", "new@example.com"), ("role", "member")])
        .await
        .assert_redirect_to("/login");

    Ok(())
}

#[laravel::test]
async fn nobody_creates_a_user_above_the_role_they_may_grant(app: Application) -> laravel::Result<()> {
    let (admin, team) = manager("admin@example.com", WorkspaceRole::Admin).await?;
    let owner = User::find(team.owner_id).await?.unwrap();

    app.post("/workspace-accounts")
        .acting_as(&admin)
        .json(account("boss@example.com", "admin"))
        .await
        .assert_forbidden();
    app.post("/workspace-accounts")
        .acting_as(&admin)
        .header("accept", "application/json")
        .json(account("boss@example.com", "owner"))
        .await
        .assert_unprocessable()
        .assert_invalid(&["role"]);

    // An admin invitation is the owner's to replace.
    WorkspaceInvitation::issue(&team, &owner, "boss@example.com", WorkspaceRole::Admin).await?;
    app.post("/workspace-accounts")
        .acting_as(&admin)
        .json(account("boss@example.com", "member"))
        .await
        .assert_forbidden();
    assert!(only_invitation().await?.is_open());
    assert!(
        !User::query()
            .filter(User::email.eq("boss@example.com"))
            .exists()
            .await?
    );
    assert_eq!(
        WorkspaceMember::query()
            .filter(WorkspaceMember::workspace_id.eq(team.id))
            .count()
            .await?,
        2
    );

    Ok(())
}
