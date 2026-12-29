use std::path::PathBuf;

use laravel::console::{Console, command};
use laravel::model::update;

use crate::actions::server_leases;
use crate::jobs::ReconcileAgentVersions;
use crate::models::{Server, ServerSetupStatus, SshKey};
use crate::services::agent::{self, releases};
use crate::services::{server, ssh_agent};

/// Publish an `openoxide-host` binary built by scripts/build-host.sh.
#[command("agent:publish")]
pub async fn publish(
    /// Path to the compiled `openoxide-host` binary.
    path: PathBuf,
    /// Version the host reports (the `host_runner` crate version).
    #[arg(long)]
    version: String,
    /// Target architecture: x86_64 or aarch64.
    #[arg(long)]
    arch: String,
    /// Queue updates for connected hosts right away.
    #[arg(long)]
    rollout: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    if !releases::is_known_arch(&arch) {
        console.error("The architecture must be x86_64 or aarch64.");
        return Ok(1);
    }

    let bytes = tokio::fs::read(&path).await?;
    publish_host(&version, &arch, bytes, console).await?;

    if rollout {
        ReconcileAgentVersions.dispatch().await?;
        console.info("Queued host updates for outdated servers.");
    }

    Ok(0)
}

/// Set up this machine as the panel owner's local server, retry a host that never connected, and
/// wait for the running panel to finish the setup.
#[command("host:local")]
pub async fn setup_local(console: &mut Console) -> laravel::Result<u8> {
    server::local::provision().await?;
    let pending = server::local::pending_setups().await?;
    if pending.is_empty() {
        return Ok(0);
    }

    console.info("Setting up this machine (Docker, host agent, Traefik); this can take a few minutes...");
    let mut code = 0;
    for setup in server::local::wait_for_setups(pending).await? {
        let message = setup.message.as_deref().unwrap_or_default();
        match setup.status {
            ServerSetupStatus::Succeeded => console.success(message),
            ServerSetupStatus::Failed => {
                console.error(message);
                code = 1;
            }
            ServerSetupStatus::Queued | ServerSetupStatus::Running => {
                console.warn("The setup has not finished yet; follow it under Servers.");
            }
        }
    }
    Ok(code)
}

/// Publish the host binary scripts/build-host.sh staged, when it changed.
#[command("host:publish")]
pub async fn publish_staged(
    /// Target architecture: x86_64 or aarch64.
    #[arg(long, default_value = "x86_64")]
    arch: String,
    /// Queue updates for outdated hosts right away.
    #[arg(long)]
    rollout: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    if !releases::is_known_arch(&arch) {
        console.error("The architecture must be x86_64 or aarch64.");
        return Ok(1);
    }
    let root = std::env::current_dir()?;
    let Some(staged) = releases::find_staged_host(&root, &arch) else {
        console.error("Nothing staged: run scripts/build-host.sh first.");
        return Ok(1);
    };

    let bytes = tokio::fs::read(&staged.binary).await?;
    publish_host(&staged.version, &arch, bytes, console).await?;
    if rollout {
        ReconcileAgentVersions.dispatch().await?;
        console.info("Queued host updates for outdated servers.");
    }
    Ok(0)
}

async fn publish_host(version: &str, arch: &str, bytes: Vec<u8>, console: &mut Console) -> laravel::Result<()> {
    let previous = releases::latest_for(arch).await?;
    let release = releases::publish_release(version, arch, bytes).await?;
    if previous.is_some_and(|previous| previous.id == release.id) {
        console.info(format!(
            "openoxide-host {} ({arch}) is already published.",
            release.version
        ));
    } else {
        console.success(format!(
            "Published openoxide-host {} ({arch}), sha256 {}.",
            release.version, release.sha256
        ));
    }
    Ok(())
}

/// Restore the previous `openoxide-host` on one server over SSH and hold back the latest release.
#[command("agent:rollback")]
pub async fn rollback(
    /// The ID of the server.
    server: u64,
    console: &mut Console,
) -> laravel::Result<u8> {
    let server = Server::query().find_or_fail(server).await?;
    let Some(key_id) = server.ssh_key_id else {
        console.error("The server has no SSH key.");
        return Ok(1);
    };
    let key = SshKey::query().find_or_fail(key_id).await?;
    let latest = match server.agent_arch.as_deref() {
        Some(arch) => releases::latest_for(arch).await?,
        None => None,
    };

    let rolled_back = async {
        let session = ssh_agent::connect(&server, &key).await?;
        ssh_agent::rollback(&session, &server, None).await?;
        ssh_agent::hold(&server, latest.map(|release| release.version)).await
    };
    let Some(outcome) = server_leases::holding(server.id, 600, rolled_back).await? else {
        console.error("Another operation is running on this server.");
        return Ok(1);
    };
    match outcome {
        Ok(()) => {
            console.success(format!("Restored the previous openoxide-host on {}.", server.name));
            Ok(0)
        }
        Err(error) => {
            console.error(format!("Rollback failed: {error}"));
            Ok(1)
        }
    }
}

/// Rotate a server's host token and push the new one over SSH.
#[command("agent:token")]
pub async fn rotate_token(
    /// The ID of the server.
    server: u64,
    console: &mut Console,
) -> laravel::Result<u8> {
    let mut server = Server::query().find_or_fail(server).await?;
    let secret = agent::new_secret();
    // The host's key is forgotten too: the reinstall below records it again.
    update!(server {
        agent_token: Some(secret.as_str()),
        agent_endpoint_id: None::<String>
    })
    .await?;
    console.success(format!("Rotated the agent token for {}.", server.name));

    let Some(key_id) = server.ssh_key_id else {
        console.warn("The server has no SSH key; reinstall the agent manually to apply the new token.");
        return Ok(0);
    };
    let key = SshKey::query().find_or_fail(key_id).await?;

    let applied = async {
        let session = ssh_agent::connect(&server, &key).await?;
        ssh_agent::install(&session, &server, None).await
    };
    let Some(outcome) = server_leases::holding(server.id, 600, applied).await? else {
        console.error("Another operation is running on this server; run the command again to apply the token.");
        return Ok(1);
    };
    match outcome {
        Ok(installed) => {
            console.success(format!("Reinstalled agent {} with the new token.", installed.version));
            Ok(0)
        }
        Err(error) => {
            console.error(format!("Could not push the new token over SSH: {error}"));
            Ok(1)
        }
    }
}
