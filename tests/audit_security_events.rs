//! Sign-ins, password resets, session revocations, terminals, certificate installs and Git OAuth
//! leave an audit event that carries no secret.

use app::actions::terminal_audit::{self, TerminalTarget};
use app::models::{AuditLog, Certificate, GitProvider, Project, Server, ServerTransport, Service, SshKey, User};
use laravel::auth::ResetPasswordEmail;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::{mail, queue};
use serde_json::{Value, json};

const PASSWORD: &str = "password123";

fn database_sessions_app() -> Application {
    app::testing::configure()
        .with_envs([("SESSION_DRIVER", "database")])
        .create()
}

fn mail_app() -> Application {
    app::testing::configure()
        .with_envs([("MAIL_MAILER", "resend"), ("RESEND_API_KEY", "test-key")])
        .create()
}

async fn owner() -> laravel::Result<User> {
    create!(User {
        name: "Owner",
        email: "owner@example.com",
        password: PASSWORD,
    })
    .await
}

async fn actions() -> laravel::Result<Vec<String>> {
    let logs = AuditLog::query().order_by(AuditLog::id.asc()).get().await?;
    Ok(logs.into_iter().map(|log| log.action).collect())
}

async fn latest(action: &str) -> laravel::Result<AuditLog> {
    AuditLog::query()
        .filter(AuditLog::action.eq(action))
        .order_by(AuditLog::id.desc())
        .first_or_fail()
        .await
}

fn metadata(log: &AuditLog) -> Value {
    serde_json::from_str(log.metadata.as_deref().expect("metadata should be recorded")).unwrap()
}

async fn assert_nothing_recorded_of(secrets: &[&str]) -> laravel::Result<()> {
    let stored = serde_json::to_string(&AuditLog::query().get().await?).unwrap();
    for secret in secrets {
        assert!(!stored.contains(secret), "`{secret}` was recorded: {stored}");
    }
    Ok(())
}

#[laravel::test]
async fn signing_in_failing_and_signing_out_are_recorded(app: Application) -> laravel::Result<()> {
    let user = owner().await?;

    app.post("/login")
        .form([("email", "nobody@example.com"), ("password", "typed-secret")])
        .await;
    assert!(actions().await?.is_empty());

    app.post("/login")
        .form([("email", user.email.as_str()), ("password", "wrong-secret")])
        .await;
    let login = app
        .post("/login")
        .form([("email", user.email.as_str()), ("password", PASSWORD)])
        .await;
    login.assert_redirect_to("/overview");
    app.post("/logout")
        .with_cookies_from(&login)
        .await
        .assert_redirect_to("/login");

    assert_eq!(actions().await?, ["auth.login_failed", "auth.login", "auth.logout"]);
    let log = latest("auth.login").await?;
    assert_eq!(
        (log.user_id, log.category.as_str(), log.resource_name.as_deref()),
        (Some(user.id), "access", Some("owner@example.com"))
    );
    assert!(log.ip_address.is_some());
    assert_nothing_recorded_of(&[PASSWORD, "wrong-secret", "typed-secret"]).await
}

#[laravel::test(app = mail_app)]
async fn requesting_and_completing_a_password_reset_are_recorded(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    owner().await?;

    app.post("/forgot-password")
        .form([("email", "owner@example.com")])
        .await
        .assert_redirect();
    let token = mail.queued::<ResetPasswordEmail>()[0].mailable().token.clone();
    app.post("/reset-password")
        .form([
            ("token", token.as_str()),
            ("email", "owner@example.com"),
            ("password", "brand-new-password"),
            ("password_confirmation", "brand-new-password"),
        ])
        .await
        .assert_redirect_to("/login");

    assert_eq!(
        actions().await?,
        ["account.password_reset_requested", "account.password_reset"]
    );
    assert_nothing_recorded_of(&[token.as_str(), "brand-new-password", PASSWORD]).await
}

#[laravel::test(app = database_sessions_app)]
async fn revoking_one_session_and_all_others_are_recorded(app: Application) -> laravel::Result<()> {
    owner().await?;
    let credentials = [("email", "owner@example.com"), ("password", PASSWORD)];
    let current = app.post("/login").form(credentials).await;
    app.post("/login").form(credentials).await;

    let sessions = app.get("/settings/active-sessions").with_cookies_from(&current).await;
    let sessions = sessions.json();
    let other = sessions
        .as_array()
        .expect("a list of sessions")
        .iter()
        .find(|session| session["is_current"] == false)
        .expect("a second session");
    let key = other["key"].as_str().unwrap();
    app.delete(format!("/settings/active-sessions/{key}"))
        .with_cookies_from(&current)
        .await
        .assert_no_content();
    app.delete("/settings/active-sessions")
        .with_cookies_from(&current)
        .await
        .assert_no_content();

    latest("account.session_revoked").await?;
    latest("account.other_sessions_revoked").await?;
    assert_nothing_recorded_of(&[key, PASSWORD]).await
}

#[laravel::test]
async fn a_host_terminal_records_the_server_and_mode(app: Application) -> laravel::Result<()> {
    let user = owner().await?;
    app.post("/ssh-keys")
        .acting_as(&user)
        .form([("name", "key"), ("generate", "true")])
        .await
        .assert_redirect();
    let key = SshKey::query().first_or_fail().await?;
    let server = create!(Server {
        user_id: user.id,
        name: "node",
        host: "127.0.0.1",
        port: 1,
        ssh_key_id: Some(key.id),
        transport: ServerTransport::Ssh,
    })
    .await?;

    app.post(format!("/servers/{}/terminal", server.id))
        .acting_as(&user)
        .json(json!({}))
        .await
        .assert_status(502);

    let log = latest("server.terminal_opened").await?;
    assert_eq!(log.resource_name.as_deref(), Some("node"));
    let metadata = metadata(&log);
    assert_eq!(
        (&metadata["mode"], &metadata["server_id"]),
        (&json!("host"), &json!(server.id))
    );
    assert!(metadata["error"].is_string());
    assert_nothing_recorded_of(&["PRIVATE KEY"]).await
}

#[laravel::test]
async fn a_service_terminal_records_the_service_server_and_container(_app: Application) -> laravel::Result<()> {
    let user = owner().await?;
    let server = create!(Server {
        user_id: user.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "shop",
        slug: "shop",
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
    })
    .await?;

    let target = TerminalTarget::ServiceContainer(&service, "shop-web-1");
    terminal_audit::record(&user, &server, target, None).await;

    let log = latest("service.terminal_opened").await?;
    assert_eq!(log.resource_name.as_deref(), Some("web"));
    assert_eq!(
        metadata(&log),
        json!({
            "mode": "container",
            "server_id": server.id,
            "service_id": service.id,
            "container": "shop-web-1",
        })
    );
    Ok(())
}

#[laravel::test]
async fn a_certificate_installation_is_recorded_without_its_key(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let user = owner().await?;
    let server = create!(Server {
        user_id: user.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    let certificate = create!(Certificate {
        user_id: user.id,
        server_id: Some(server.id),
        name: "edge",
        certificate_path: "edge",
        certificate_data: "certificate-body",
        private_key_encrypted: "private-key-body",
        source: "custom",
    })
    .await?;

    app.post(format!("/certificates/{}/installations", certificate.id))
        .acting_as(&user)
        .await
        .assert_redirect();

    let log = latest("certificate.install_requested").await?;
    assert_eq!(log.resource_name.as_deref(), Some("edge"));
    assert_eq!(metadata(&log), json!({ "server_id": server.id }));
    assert_nothing_recorded_of(&["certificate-body", "private-key-body"]).await
}

#[laravel::test]
async fn connecting_a_git_provider_is_recorded_without_tokens_or_secrets(app: Application) -> laravel::Result<()> {
    let user = owner().await?;
    let config = [("client_id", "app-id"), ("client_secret", "app-secret")]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let provider = create!(GitProvider {
        user_id: user.id,
        name: "forge",
        provider_type: "gitea",
        url: Some("https://git.acme.com"),
        config_json: &config,
        configured: false,
    })
    .await?;
    let pending = json!({ "git_oauth": {
        "provider_id": provider.id, "state": "s1",
        "redirect_uri": "http://panel.test/git-providers/oauth/callback",
    }});
    let _http = client::fake().with(
        "*",
        json!({ "access_token": "access-secret", "refresh_token": "refresh-secret" }),
    );

    app.get("/git-providers/oauth/callback?code=code-secret&state=s1")
        .acting_as(&user)
        .with_session(pending)
        .await
        .assert_redirect_to("/git-providers");

    let log = latest("git_provider.connected").await?;
    assert_eq!(
        (log.resource_name.as_deref(), log.metadata.as_deref()),
        (Some("forge"), Some("gitea"))
    );
    assert_nothing_recorded_of(&["app-secret", "access-secret", "refresh-secret", "code-secret"]).await
}
