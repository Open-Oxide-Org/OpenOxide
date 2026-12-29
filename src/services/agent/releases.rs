//! Published `openoxide-host` builds, plus the auto-publish check that lets
//! server setup use a staged build (`scripts/build-host.sh`) without a manual publish step.

use std::path::{Path, PathBuf};

use laravel::model::create;
use laravel::storage;
use sha2::{Digest, Sha256};

use crate::config::agent::Agent;
use crate::config::servers::Servers;
use crate::models::{AgentRelease, Server};
use crate::services::urls::host_of;

/// Directory `scripts/build-host.sh` stages builds in.
const STAGING_DIR: &str = "storage/app/agent";
const DEFAULT_VERSION: &str = "0.1.0";
/// Length of the content hash in a version label; `openoxide-host` reports the same.
const BUILD_HASH_LEN: usize = 12;

pub const HOST_BINARY: &str = "openoxide-host";

pub fn is_known_arch(arch: &str) -> bool {
    matches!(arch, "x86_64" | "aarch64")
}

pub async fn latest_for(arch: &str) -> laravel::Result<Option<AgentRelease>> {
    let channel = laravel::config().section::<Agent>().channel.clone();

    AgentRelease::query()
        .filter(AgentRelease::arch.eq(arch))
        .filter(AgentRelease::channel.eq(channel))
        .filter(AgentRelease::storage_path.ends_with(format!("/{HOST_BINARY}")))
        .order_by(AgentRelease::id.desc())
        .first()
        .await
}

pub fn public_url() -> String {
    let config = laravel::config();
    let url = config
        .section::<Agent>()
        .public_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| config.app.url.trim());

    url.trim_end_matches('/').to_string()
}

pub fn is_loopback_url(url: &str) -> bool {
    host_of(url).is_some_and(|host| host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1")
}

/// `host:port` hosts reach the panel's UDP socket on: `OPENOXIDE_IROH_PUBLIC`, or the panel's
/// public host and the listener's port. `None` when the panel does not listen.
pub fn panel_address() -> Option<String> {
    let section = laravel::config().section::<Agent>().clone();
    let port = listen_port(&section)?;
    if let Some(explicit) = explicit_address(&section) {
        return Some(explicit);
    }
    Some(format!("{}:{port}", host_of(&public_url())?))
}

/// Like [`panel_address`], but the panel's own machine always dials loopback: its public address
/// often does not route back to itself (cloud NAT, home routers, firewalls).
pub fn panel_address_for(server: &Server) -> Option<String> {
    let section = laravel::config().section::<Agent>().clone();
    let listens_on_loopback = section.iroh_bind.as_deref().is_some_and(|listen| {
        let host = listen.trim().rsplit_once(':').map_or("", |(host, _)| host);
        matches!(host, "0.0.0.0" | "[::]" | "127.0.0.1" | "localhost")
    });
    if is_panel_machine(server) && listens_on_loopback {
        return listen_port(&section).map(|port| format!("127.0.0.1:{port}"));
    }
    panel_address()
}

fn is_panel_machine(server: &Server) -> bool {
    ["host.docker.internal", "localhost", "127.0.0.1", "::1"]
        .iter()
        .any(|host| server.host.trim().eq_ignore_ascii_case(host))
        || (server.is_local == Some(true)
            && laravel::config()
                .section::<Servers>()
                .current_host()
                .is_some_and(|host| server.host.trim().eq_ignore_ascii_case(host)))
}

fn explicit_address(section: &Agent) -> Option<String> {
    let explicit = section.iroh_public.as_deref()?.trim();
    (!explicit.is_empty()).then(|| explicit.to_string())
}

fn listen_port(section: &Agent) -> Option<String> {
    let (_, port) = section.iroh_bind.as_deref()?.trim().rsplit_once(':')?;
    Some(port.to_string())
}

pub fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `<base>+<content hash>`, so every distinct build has its own version.
pub fn version_label(version: &str, sha256: &str) -> String {
    let base = version.split_once('+').map_or(version, |(base, _)| base);
    format!("{base}+{}", &sha256[..BUILD_HASH_LEN])
}

/// Whether the server should move to `release`: it runs another build and has not rolled this one back.
pub fn needs_update(server: &Server, release: &AgentRelease) -> bool {
    server.agent_held_version.as_deref() != Some(release.version.as_str())
        && !runs_release(server.agent_version.as_deref(), release)
}

/// Whether a host reporting `reported` runs `release`. The content hash decides when the host sends
/// one; hosts built before that report a bare version.
pub fn runs_release(reported: Option<&str>, release: &AgentRelease) -> bool {
    reported.is_some_and(|reported| match reported.split_once('+') {
        Some((_, hash)) if hash.len() == BUILD_HASH_LEN => release.sha256.starts_with(hash),
        _ => reported == release.version,
    })
}

/// Drops releases of the retired WebSocket `openoxide-agent`, which hosts cannot run; `latest_for`
/// already ignores them, but they would collide with a host published under the same version.
async fn retire_legacy_agents(arch: &str) -> laravel::Result<()> {
    AgentRelease::query()
        .filter(AgentRelease::arch.eq(arch))
        .filter(AgentRelease::storage_path.ends_with("/openoxide-agent"))
        .delete()
        .await?;
    Ok(())
}

/// Makes `bytes` the latest release for `arch`; a no-op when they already are.
pub async fn publish_release(version: &str, arch: &str, bytes: Vec<u8>) -> laravel::Result<AgentRelease> {
    retire_legacy_agents(arch).await?;
    let sha256 = hex_digest(&bytes);
    if let Some(latest) = latest_for(arch).await?
        && latest.sha256 == sha256
    {
        return Ok(latest);
    }

    let section = laravel::config().section::<Agent>().clone();
    let version = version_label(version, &sha256);
    let storage_path = format!("agent/{arch}/{version}/{HOST_BINARY}");
    let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);

    storage::disk(&section.disk)?.put(&storage_path, bytes).await?;
    // Re-publishing an older build moves it back to the front.
    AgentRelease::query()
        .filter(AgentRelease::arch.eq(arch))
        .filter(AgentRelease::version.eq(version.as_str()))
        .delete()
        .await?;

    create!(AgentRelease {
        version: version.as_str(),
        arch: arch,
        sha256: sha256.as_str(),
        size: size,
        storage_path: storage_path.as_str(),
        disk: section.disk.as_str(),
        channel: section.channel.as_str(),
    })
    .await
}

/// A host build found on disk, ready to publish.
pub struct StagedHost {
    pub binary: PathBuf,
    pub version: String,
}

pub fn find_staged_host(root: &Path, arch: &str) -> Option<StagedHost> {
    let staged = root.join(STAGING_DIR).join(arch);
    let built = root
        .join("target")
        .join(format!("{arch}-unknown-linux-musl"))
        .join("agent")
        .join(HOST_BINARY);

    let binary = [staged.join(HOST_BINARY), built]
        .into_iter()
        .find(|path| path.is_file())?;
    let version = std::fs::read_to_string(staged.join("VERSION"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_VERSION.to_string());

    Some(StagedHost { binary, version })
}

/// The auto-publish check run before every install: publishes a staged build never published before.
/// A build that was published once is left alone, so a stale staging directory cannot downgrade hosts.
pub async fn publish_staged(root: &Path, arch: &str) -> laravel::Result<Option<AgentRelease>> {
    let Some(staged) = find_staged_host(root, arch) else {
        return Ok(None);
    };
    let bytes = tokio::fs::read(&staged.binary).await?;
    let known = AgentRelease::query()
        .filter(AgentRelease::arch.eq(arch))
        .filter(AgentRelease::sha256.eq(hex_digest(&bytes)))
        .first()
        .await?
        .is_some();
    let release = if known {
        None
    } else {
        let release = publish_release(&staged.version, arch, bytes).await?;
        tracing::info!(version = %release.version, arch, "Published the staged openoxide-host build");
        Some(release)
    };

    Ok(release)
}

#[cfg(test)]
#[path = "releases_test.rs"]
mod tests;
