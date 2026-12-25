use app::models::{MailProvider, NotificationChannel, User, Workspace};
use app::services::notifications::{NotificationEvent, dispatch_alert, send_to_channel};
use laravel::http::client;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const RESEND: &str = "https://api.resend.com/emails";

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Ops",
        email: email,
        password: "password123",
    })
    .await
}

async fn resend_provider(owner: &User, workspace: &Workspace, name: &str) -> laravel::Result<MailProvider> {
    create!(MailProvider {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: name,
        kind: "resend",
        api_key_encrypted: Some("re_secret"),
        from_address: "panel@example.com",
        from_name: Some("Acme Panel"),
    })
    .await
}

async fn setup(email: &str) -> laravel::Result<(User, Workspace, MailProvider)> {
    let owner = user(email).await?;
    let workspace = Workspace::open_personal(&owner).await?;
    let provider = resend_provider(&owner, &workspace, "Primary mail").await?;

    Ok((owner, workspace, provider))
}

fn form(name: &str, provider_id: u64, to: &str) -> Value {
    json!({
        "name": name,
        "kind": "smtp",
        "mail_provider_id": provider_id,
        "config": { "to_addresses": to, "smtp_host": "ignored.test", "password": "ignored", "api_key": "ignored" },
    })
}

async fn only_channel() -> laravel::Result<NotificationChannel> {
    let mut channels = NotificationChannel::query().get().await?;
    assert_eq!(channels.len(), 1);

    Ok(channels.remove(0))
}

#[laravel::test]
async fn an_email_channel_sends_through_its_mail_provider(app: Application) -> laravel::Result<()> {
    let http = client::fake().with(RESEND, json!({ "id": "1" }));
    let (owner, _, provider) = setup("owner@example.com").await?;

    app.post("/notification-channels")
        .acting_as(&owner)
        .json(form("ops", provider.id, "ops@example.com, oncall@example.com"))
        .await
        .assert_redirect_to("/notification-channels");

    let channel = only_channel().await?;
    assert_eq!(channel.mail_provider_id, Some(provider.id));
    assert_eq!(channel.kind, "resend", "the type follows the provider");
    assert_eq!(channel.config_encrypted.smtp_host, None);
    assert_eq!(channel.config_encrypted.password, None);
    assert_eq!(channel.config_encrypted.api_key, None);

    app.post(format!("/notification-channels/{}/test", channel.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("ok", true);
    dispatch_alert(owner.id, NotificationEvent::AppDeploy, "Deployed web", "All good <b>").await;
    send_to_channel(&channel, "From a workflow", "done")
        .await
        .expect("the message is sent");

    for to in ["ops@example.com", "oncall@example.com"] {
        http.assert_sent(|request| {
            let body: Value = request.json().unwrap();
            request.url() == RESEND
                && request.header("authorization") == Some("Bearer re_secret")
                && body["to"] == json!([to])
                && body["from"] == "Acme Panel <panel@example.com>"
                && body["subject"] == "Deployed web"
                && body["html"].as_str().unwrap().contains("All good &lt;b&gt;")
        });
    }

    let page = app.get("/notification-channels").acting_as(&owner).await;
    page.assert_inertia()
        .equals("channels.0.mail_provider_id", provider.id)
        .equals(
            "channels.0.summary",
            "Primary mail · ops@example.com, oncall@example.com",
        )
        .equals("mail_providers.0.name", "Primary mail")
        .equals("mail_providers.0.kind", "resend")
        .missing("mail_providers.0.api_key_encrypted")
        .missing("mail_providers.0.password_encrypted");

    Ok(())
}

#[laravel::test]
async fn testing_the_form_sends_through_the_picked_provider(app: Application) -> laravel::Result<()> {
    let http = client::fake().with(RESEND, json!({ "id": "1" }));
    let (owner, _, provider) = setup("owner@example.com").await?;

    app.post("/notification-channels/test")
        .acting_as(&owner)
        .json(json!({ "kind": "resend", "mail_provider_id": provider.id, "config": { "to_addresses": "ops@example.com" } }))
        .await
        .assert_ok()
        .assert_json_path("ok", true);

    http.assert_sent(|request| request.url() == RESEND);
    assert_eq!(NotificationChannel::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn a_provider_channel_needs_valid_recipients(app: Application) -> laravel::Result<()> {
    let (owner, _, provider) = setup("owner@example.com").await?;

    for to in ["", "not-an-address"] {
        app.post("/notification-channels")
            .acting_as(&owner)
            .header("accept", "application/json")
            .json(form("ops", provider.id, to))
            .await
            .assert_unprocessable()
            .assert_invalid(&["config.to_addresses"]);
    }

    Ok(())
}

#[laravel::test]
async fn another_workspaces_mail_provider_is_rejected_and_never_listed(app: Application) -> laravel::Result<()> {
    let http = client::fake();
    let (owner, _, own) = setup("owner@example.com").await?;
    let (_, _, strangers) = setup("stranger@example.com").await?;
    // The owner's own provider, but from a workspace the channel does not belong to.
    let elsewhere = Workspace::open(&owner, "Elsewhere", false).await?;
    let other = resend_provider(&owner, &elsewhere, "Other mail").await?;

    app.post("/notification-channels")
        .acting_as(&owner)
        .json(form("ops", own.id, "ops@example.com"))
        .await
        .assert_redirect_to("/notification-channels");
    let channel = only_channel().await?;

    for foreign in [strangers.id, other.id] {
        app.post("/notification-channels")
            .acting_as(&owner)
            .header("accept", "application/json")
            .json(form("sneaky", foreign, "ops@example.com"))
            .await
            .assert_unprocessable()
            .assert_invalid(&["mail_provider_id"]);
        app.patch(format!("/notification-channels/{}", channel.id))
            .acting_as(&owner)
            .header("accept", "application/json")
            .json(form("ops", foreign, "ops@example.com"))
            .await
            .assert_unprocessable()
            .assert_invalid(&["mail_provider_id"]);
        app.post("/notification-channels/test")
            .acting_as(&owner)
            .header("accept", "application/json")
            .json(
                json!({ "kind": "smtp", "mail_provider_id": foreign, "config": { "to_addresses": "ops@example.com" } }),
            )
            .await
            .assert_unprocessable()
            .assert_invalid(&["mail_provider_id"]);
    }

    assert_eq!(only_channel().await?.mail_provider_id, Some(own.id));
    app.get("/notification-channels")
        .acting_as(&owner)
        .await
        .assert_inertia()
        .has_count("mail_providers", 1)
        .equals("mail_providers.0.id", own.id);

    // A link that bypassed the form still sends nothing.
    let mut channel = only_channel().await?;
    update!(channel {
        mail_provider_id: Some(strangers.id),
    })
    .await?;
    send_to_channel(&channel, "Alert", "body")
        .await
        .expect_err("a foreign provider is never used");
    http.assert_nothing_sent();

    Ok(())
}

#[laravel::test]
async fn an_inline_channel_keeps_working_and_can_move_to_a_provider(app: Application) -> laravel::Result<()> {
    let http = client::fake().with(RESEND, json!({ "id": "1" }));
    let (owner, _, provider) = setup("owner@example.com").await?;

    app.post("/notification-channels")
        .acting_as(&owner)
        .json(json!({
            "name": "old",
            "kind": "resend",
            "config": { "api_key": "re_inline", "from_address": "old@example.com", "to_addresses": "ops@example.com" },
        }))
        .await
        .assert_redirect_to("/notification-channels");
    let channel = only_channel().await?;
    assert_eq!(channel.mail_provider_id, None);

    send_to_channel(&channel, "Inline", "body").await.expect("sent");
    http.assert_sent(|request| request.header("authorization") == Some("Bearer re_inline"));

    app.patch(format!("/notification-channels/{}", channel.id))
        .acting_as(&owner)
        .json(form("old", provider.id, "ops@example.com"))
        .await
        .assert_redirect_to("/notification-channels");

    let moved = only_channel().await?;
    assert_eq!(moved.mail_provider_id, Some(provider.id));
    assert_eq!(moved.config_encrypted.api_key, None, "the old key is dropped");
    send_to_channel(&moved, "Linked", "body").await.expect("sent");
    http.assert_sent(|request| request.header("authorization") == Some("Bearer re_secret"));

    Ok(())
}

#[laravel::test]
async fn a_mail_provider_in_use_cannot_be_deleted(app: Application) -> laravel::Result<()> {
    let (owner, _, provider) = setup("owner@example.com").await?;
    app.post("/notification-channels")
        .acting_as(&owner)
        .json(form("ops", provider.id, "ops@example.com"))
        .await
        .assert_redirect_to("/notification-channels");

    app.delete(format!("/mail-providers/{}", provider.id))
        .acting_as(&owner)
        .header("accept", "application/json")
        .await
        .assert_unprocessable()
        .assert_invalid(&["mail_provider"]);
    assert!(MailProvider::find(provider.id).await?.is_some());

    app.delete(format!("/notification-channels/{}", only_channel().await?.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/notification-channels");
    app.delete(format!("/mail-providers/{}", provider.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/mail-providers");
    assert!(MailProvider::find(provider.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn a_channel_whose_provider_is_gone_says_so_and_sends_nothing(app: Application) -> laravel::Result<()> {
    let http = client::fake();
    let (owner, _, provider) = setup("owner@example.com").await?;
    app.post("/notification-channels")
        .acting_as(&owner)
        .json(form("ops", provider.id, "ops@example.com"))
        .await
        .assert_redirect_to("/notification-channels");

    // As when its workspace or owner is removed, which the handler's guard does not cover.
    provider.delete().await?;

    let channel = only_channel().await?;
    assert_eq!(channel.mail_provider_id, None);
    let error = send_to_channel(&channel, "Alert", "body").await.unwrap_err();
    assert_eq!(error, "Pick a Mail / SMTP provider for this channel.");
    app.post(format!("/notification-channels/{}/test", channel.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("ok", false);
    http.assert_nothing_sent();

    Ok(())
}
