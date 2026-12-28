//! A host that reports a tool missing has it installed by the panel, then gets the command again.

mod support;

use std::time::Duration;

use app::models::{Server, ServerTransport, User};
use app::services::server::executor::ServerExecutor;
use host_runner::service::HostConfig;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{spawn_host_finding, tunnel_listener, wait_until_live};

async fn host_without_tools(email: &str, allow_shell: bool) -> laravel::Result<(ServerExecutor, impl Sized)> {
    let user = create!(User {
        name: "Tool Owner",
        email: email,
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "bare-node",
        host: "192.168.56.20",
        agent_token: Some("s3cret"),
    })
    .await?;
    // Agent only, so nothing here can fall back to SSH.
    update!(server {
        transport: ServerTransport::Agent
    })
    .await?;

    let bin = tempfile::tempdir().unwrap();
    let power = spawn_host_finding(
        tunnel_listener().await,
        format!("{}.s3cret", server.id),
        "bare-1",
        HostConfig {
            allow_shell,
            ..Default::default()
        },
        vec![bin.path().to_path_buf()],
    );
    let server: Server = wait_until_live(server.id).await;
    Ok((ServerExecutor::new(&server).unwrap(), (power, bin)))
}

#[laravel::test]
async fn a_missing_tool_that_cannot_be_installed_says_so(_app: Application) -> laravel::Result<()> {
    let (executor, _host) = host_without_tools("tools-closed@example.com", false).await?;

    let error = executor
        .exec(
            "tar",
            &["-xf", "/opt/openoxide/a", "-C", "/opt/openoxide"],
            b"",
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();

    assert!(
        error.contains("`tar` is missing on this server and could not be installed"),
        "{error}"
    );
    Ok(())
}

/// The install check runs over the host's shell and finds this machine's own `tar`, so nothing is
/// installed here; the command is then sent once more, and only once.
#[laravel::test]
async fn a_missing_tool_is_ensured_over_the_host_shell_and_retried_once(_app: Application) -> laravel::Result<()> {
    let (executor, _host) = host_without_tools("tools-open@example.com", true).await?;

    let error = executor
        .exec(
            "tar",
            &["-xf", "/opt/openoxide/a", "-C", "/opt/openoxide"],
            b"",
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();

    assert!(error.ends_with("spawn: `tar` not found"), "{error}");
    Ok(())
}
