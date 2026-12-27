//! Deleting a server removes its host agent when it safely can, and never depends on doing so.
//! No case here may reach a real machine: keys are unusable and remote hosts do not resolve.

use app::events::AuditRecorded;
use app::models::{Server, SshKey, User};
use laravel::event::{self, EventFake};
use laravel::model::create;
use laravel::testing::prelude::*;

async fn unusable_key(owner: &User) -> laravel::Result<SshKey> {
    create!(SshKey {
        user_id: owner.id,
        name: "key",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "not-a-key",
        fingerprint: "SHA256:x",
    })
    .await
}

async fn server(owner: &User, host: &str, key: Option<u64>, token: Option<&str>) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "node",
        host: host,
        port: 1,
        ssh_key_id: key,
        agent_token: token,
        host_fingerprint: Some("SHA256:pinned"),
    })
    .await
}

async fn delete(app: &Application, owner: &User, server: &Server) -> laravel::Result<()> {
    app.delete(format!("/servers/{}", server.id))
        .acting_as(owner)
        .await
        .assert_redirect_to("/servers");
    assert!(Server::find(server.id).await?.is_none());
    Ok(())
}

fn audited(events: &EventFake, expected: &'static str) {
    events.assert_dispatched_where(|event: &AuditRecorded| {
        event.action == "server.deleted" && event.metadata.as_deref().is_some_and(|meta| meta.contains(expected))
    });
}

#[laravel::test]
async fn a_server_without_an_ssh_key_is_still_deleted(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server(&owner, "gone.invalid", None, Some("secret")).await?;
    let events = event::fake();

    delete(&app, &owner, &server).await?;

    audited(&events, r#""agent_cleanup":"skipped_no_ssh_key""#);
    Ok(())
}

#[laravel::test]
async fn an_unreachable_server_is_deleted_and_the_failure_recorded(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let key = unusable_key(&owner).await?;
    let server = server(&owner, "gone.invalid", Some(key.id), Some("secret")).await?;
    let events = event::fake();

    delete(&app, &owner, &server).await?;

    audited(&events, r#""agent_cleanup":"failed: "#);
    Ok(())
}

#[laravel::test]
async fn the_panel_machine_is_never_uninstalled(app: Application) -> laravel::Result<()> {
    for host in ["localhost", "127.0.0.1", "::1", "host.docker.internal"] {
        let owner = User::factory().create().await?;
        let key = unusable_key(&owner).await?;
        let server = server(&owner, host, Some(key.id), Some("secret")).await?;
        let events = event::fake();

        delete(&app, &owner, &server).await?;

        audited(&events, r#""agent_cleanup":"skipped_local""#);
    }
    Ok(())
}

#[laravel::test]
async fn an_alias_of_the_local_host_is_never_uninstalled(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let key = unusable_key(&owner).await?;
    create!(Server {
        user_id: owner.id,
        is_local: Some(true),
        name: "localhost",
        host: "192.0.2.1",
        host_fingerprint: Some("SHA256:pinned"),
    })
    .await?;
    let alias = server(&owner, "panel.invalid", Some(key.id), Some("secret")).await?;
    let events = event::fake();

    delete(&app, &owner, &alias).await?;

    audited(&events, r#""agent_cleanup":"skipped_local""#);
    Ok(())
}

#[laravel::test]
async fn a_duplicate_record_keeps_the_host_for_the_other(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let key = unusable_key(&owner).await?;
    let kept = server(&owner, "twice.invalid", Some(key.id), Some("secret")).await?;
    let duplicate = server(&owner, "twice.invalid", Some(key.id), Some("secret")).await?;
    let events = event::fake();

    delete(&app, &owner, &duplicate).await?;

    assert!(Server::find(kept.id).await?.is_some());
    audited(&events, r#""agent_cleanup":"skipped_shared_host""#);
    Ok(())
}

#[laravel::test]
async fn a_server_without_an_agent_has_nothing_to_clean_up(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let key = unusable_key(&owner).await?;
    let server = server(&owner, "gone.invalid", Some(key.id), None).await?;
    let events = event::fake();

    delete(&app, &owner, &server).await?;

    audited(&events, r#""agent_cleanup":"skipped_no_agent""#);
    Ok(())
}
