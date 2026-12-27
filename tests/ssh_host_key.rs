//! Trust on first use: a server's host key is saved once and never silently replaced.

use app::models::{Server, SshKey, User};
use app::services::{ssh, ssh_agent};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::exec::{CommandExecutor, SshHostKey};

// Port 1 on loopback refuses connections, so any capture attempt fails.
async fn server(fingerprint: Option<&str>) -> laravel::Result<Server> {
    let user = User::factory().create().await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "remote",
        host: "127.0.0.1",
        port: 1,
    })
    .await?;
    update!(server {
        host_fingerprint: fingerprint.map(str::to_string),
    })
    .await?;
    Ok(server)
}

async fn saved(server: &Server) -> laravel::Result<Option<String>> {
    Ok(Server::find_or_fail(server.id).await?.host_fingerprint)
}

#[laravel::test]
async fn a_stored_key_is_reused_without_capturing(_app: Application) -> laravel::Result<()> {
    let server = server(Some("SHA256:pinned")).await?;
    let key = create!(SshKey {
        user_id: server.user_id,
        name: "key",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "unused",
        fingerprint: "SHA256:x",
    })
    .await?;

    assert_eq!(ssh::trusted_host_key(&server).await, Ok("SHA256:pinned".into()));
    let CommandExecutor::Remote(remote) = ssh::remote_executor_for(&server, &key).await.unwrap() else {
        panic!("expected an SSH executor");
    };
    assert!(matches!(remote.host_key(), SshHostKey::PinnedSha256(pin) if pin == "SHA256:pinned"));
    Ok(())
}

#[laravel::test]
async fn the_first_key_is_saved_and_later_ones_do_not_replace_it(_app: Application) -> laravel::Result<()> {
    for missing in [None, Some("")] {
        let server = server(missing).await?;

        let first = ssh::pin_host_key(&server, "SHA256:first".into()).await;
        assert_eq!(first, Ok("SHA256:first".into()));
        assert_eq!(saved(&server).await?.as_deref(), Some("SHA256:first"));

        let second = ssh::pin_host_key(&server, "SHA256:other".into()).await;
        assert_eq!(second, Ok("SHA256:first".into()));
        assert_eq!(saved(&server).await?.as_deref(), Some("SHA256:first"));

        // `server` still holds no key; the saved one is used instead of capturing again.
        assert_eq!(ssh::trusted_host_key(&server).await, Ok("SHA256:first".into()));
    }
    Ok(())
}

#[laravel::test]
async fn a_key_from_a_previous_address_is_not_saved(_app: Application) -> laravel::Result<()> {
    let stale = server(None).await?;
    let mut edited = stale.clone();
    update!(edited { host: "198.51.100.7" }).await?;

    ssh::pin_host_key(&stale, "SHA256:old-host".into()).await.unwrap();

    assert_eq!(saved(&stale).await?, None);
    Ok(())
}

#[laravel::test]
async fn a_failed_capture_saves_nothing(_app: Application) -> laravel::Result<()> {
    for missing in [None, Some("")] {
        let server = server(missing).await?;

        let error = ssh::trusted_host_key(&server).await.unwrap_err();

        assert!(error.starts_with("Host key capture failed"), "{error}");
        assert_eq!(saved(&server).await?.as_deref(), missing);
        assert!(ssh::pin_host_key(&server, String::new()).await.is_err());
    }
    Ok(())
}

#[laravel::test]
async fn an_invalid_port_is_reported(_app: Application) -> laravel::Result<()> {
    let mut server = server(None).await?;
    update!(server { port: 70_000 }).await?;

    assert_eq!(ssh::trusted_host_key(&server).await, Err("Invalid SSH port".into()));
    let key = create!(SshKey {
        user_id: server.user_id,
        name: "key",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "unused",
        fingerprint: "SHA256:x",
    })
    .await?;
    assert!(ssh_agent::connect(&server, &key).await.is_err());
    Ok(())
}
