//! The panel upgrades a linked host over its tunnel, with no SSH key anywhere.

mod support;

use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use app::jobs::UpdateAgent;
use app::models::{Server, User};
use app::services::agent::releases;
use host_runner::service::{HostConfig, HostService};
use host_runner::tunnel::{self, TunnelConfig};
use host_runner::update::{Layout, Supervisor};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{tunnel_listener, wait_until_live};

#[derive(Default)]
struct Recorded(Mutex<usize>);

impl Supervisor for Recorded {
    fn launch<'a>(
        &'a self,
        _: &'a Path,
        _: Vec<String>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        *self.0.lock().unwrap() += 1;
        Box::pin(async { Ok(()) })
    }

    fn restart(&self) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
}

fn impatient_app() -> laravel::testing::prelude::Application {
    app::testing::configure()
        .with_envs([("OPENOXIDE_AGENT_RECOVERY_WAIT_SECONDS", "1")])
        .create()
}

/// The fake never swaps, so the panel must notice the old build stayed and hold the release.
#[laravel::test(app = impatient_app)]
async fn an_update_travels_over_the_tunnel_and_an_unconfirmed_one_is_held(app: Application) -> laravel::Result<()> {
    let user = create!(User {
        name: "Update Owner",
        email: "self-update@example.com",
        password: "password123",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "edge",
        host: "192.0.2.40",
        agent_token: Some("s3cret"),
    })
    .await?;
    let dir = tempfile::tempdir()?;
    let layout = Layout {
        binary: dir.path().join("openoxide-host"),
        marker: dir.path().join("update.confirmed"),
    };
    std::fs::write(&layout.binary, b"old build")?;
    let supervisor = Arc::new(Recorded::default());
    let svc = Arc::new(
        HostService::new(Default::default(), HostConfig::default()).with_updater(layout.clone(), supervisor.clone()),
    );
    let config = TunnelConfig {
        endpoint: tunnel_listener().await.parse().unwrap(),
        fallbacks: Vec::new(),
        token: format!("{}.s3cret", server.id),
        instance_id: "edge-1".into(),
        tls: false,
        mtls: None,
    };
    tokio::spawn(tunnel::run(config, svc, std::future::pending()));
    let mut server = wait_until_live(server.id).await;
    let release = releases::publish_release("9.9.4", "x86_64", b"newer host".to_vec()).await?;
    update!(server {
        agent_arch: Some("x86_64")
    })
    .await?;

    app.job(UpdateAgent { server_id: server.id }).await.assert_failed();

    assert_eq!(*supervisor.0.lock().unwrap(), 1, "the swap was scheduled");
    assert_eq!(std::fs::read(layout.staged())?, b"newer host");
    let server = Server::query().find_or_fail(server.id).await?;
    assert_eq!(server.agent_held_version, Some(release.version));
    Ok(())
}
