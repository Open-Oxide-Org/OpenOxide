use std::time::Duration;

use laravel::model::update;
use os::OsCli;
use os::exec::script::IntoCommand;
use os::exec::script::dsl::OutputTarget;
use os::exec::{CommandExecutor, ExecStreamEvent, LocalExecutor, RemoteExecutor, SshAuth, SshHostKey};
use os::file::FileMode;
use os::ssh::{capture_host_key, connect_russh, execute_russh_cmd, execute_russh_cmd_stream};
use platform::utils::setup::HostTool;
use sh_macros::sh;
use tokio::sync::mpsc;

use crate::config::timeouts::Timeouts;
use crate::models::{Server, ServerTransport, SshKey};
use crate::services::agent;
use crate::services::ssh_agent::{self, emit_log};

/// Time enough for a healthy host to answer, short enough to hold a request for.
const REACH_TIMEOUT: Duration = Duration::from_secs(5);

/// Fails fast, before any work is queued or attempted, when the host's SSH port does not answer.
pub async fn ensure_reachable(server: &Server) -> Result<(), String> {
    let port = u16::try_from(server.port).map_err(|_| "Invalid SSH port".to_string())?;
    capture_fingerprint(&server.host, port, REACH_TIMEOUT)
        .await
        .map(drop)
        .map_err(|_| {
            format!(
                "{} is unreachable: SSH on {}:{port} did not answer. Check that the server is online.",
                server.name, server.host
            )
        })
}

pub struct ServerProbe {
    pub via: &'static str,
    pub host_fingerprint: Option<String>,
    pub os_info: String,
    pub docker_version: Option<String>,
    pub agent_version: Option<String>,
    pub fallback_reason: Option<String>,
}

pub fn build_auth(key: &SshKey) -> SshAuth {
    SshAuth::KeyPair {
        private_key: key.private_key_encrypted.to_string(),
        public_key: Some(key.public_key.clone()),
        passphrase: None,
    }
}

/// The pinned host key of a saved server. The first one seen is stored before it is trusted, and a
/// stored one is never replaced: a different key is rejected when connecting.
pub async fn trusted_host_key(server: &Server) -> Result<String, String> {
    if let Some(pinned) = pinned_fingerprint(server.host_fingerprint.as_deref()) {
        return Ok(pinned);
    }
    // The caller's copy may predate a pin saved by another connection.
    if let Some(pinned) = saved_fingerprint(server).await? {
        return Ok(pinned);
    }
    let port = u16::try_from(server.port).map_err(|_| "Invalid SSH port".to_string())?;
    let captured = capture_fingerprint(&server.host, port, Duration::from_secs(15)).await?;
    pin_host_key(server, captured).await
}

/// Saves `captured` unless a key is already pinned, and returns whichever one is now trusted.
pub async fn pin_host_key(server: &Server, captured: String) -> Result<String, String> {
    if captured.is_empty() {
        return Err("Host key capture failed: empty fingerprint".to_string());
    }
    // Matching the address keeps a key read from an old host off an edited server.
    update!(Server::query().filter(
        Server::id.eq(server.id)
            & Server::host.eq(server.host.as_str())
            & Server::port.eq(server.port)
            & (Server::host_fingerprint.is_null() | Server::host_fingerprint.eq(""))
    ) {
        host_fingerprint: Some(captured.as_str()),
    })
    .await
    .map_err(|e| format!("Could not save the host key: {e}"))?;

    Ok(saved_fingerprint(server).await?.unwrap_or(captured))
}

async fn saved_fingerprint(server: &Server) -> Result<Option<String>, String> {
    let saved = Server::find(server.id)
        .await
        .map_err(|e| format!("Could not read the saved host key: {e}"))?;
    Ok(saved
        .filter(|saved| saved.host == server.host && saved.port == server.port)
        .and_then(|saved| pinned_fingerprint(saved.host_fingerprint.as_deref())))
}

fn pinned_fingerprint(stored: Option<&str>) -> Option<String> {
    stored.filter(|fingerprint| !fingerprint.is_empty()).map(str::to_string)
}

async fn capture_fingerprint(host: &str, port: u16, timeout: Duration) -> Result<String, String> {
    capture_host_key(host, port, timeout)
        .await
        .map(|key| key.fingerprint)
        .map_err(|e| format!("Host key capture failed: {e}"))
}

pub(super) fn connect_error(error: impl std::fmt::Display) -> String {
    let error = error.to_string();
    // russh's wording for a key that does not match the pin.
    if error.contains("Unknown server key") {
        format!(
            "SSH connection failed: the server's host key does not match the saved fingerprint. This may be a man-in-the-middle attack; if the server was reinstalled, verify its new key before trusting it. ({error})"
        )
    } else {
        format!("SSH connection failed: {error}")
    }
}

pub async fn remote_executor_for(server: &Server, key: &SshKey) -> Result<CommandExecutor, String> {
    let port = u16::try_from(server.port).map_err(|_| "Invalid SSH port".to_string())?;
    let fingerprint = trusted_host_key(server).await?;

    let auth = build_auth(key);
    let host_key = SshHostKey::PinnedSha256(fingerprint);
    let mut executor = RemoteExecutor::new(&server.host, port, &server.username, auth, host_key);
    if server.needs_sudo() {
        executor = executor.with_sudo();
    }
    Ok(CommandExecutor::Remote(Box::new(executor)))
}

pub async fn bootstrap_ssh_key(
    host: &str,
    port: i32,
    username: &str,
    password: &str,
    public_key: &str,
) -> Result<String, String> {
    let port = u16::try_from(port).map_err(|_| "Invalid SSH port".to_string())?;
    let timeout = Duration::from_secs(10);

    // No server is saved yet; the caller stores the returned key with it.
    let fingerprint = capture_fingerprint(host, port, timeout).await?;

    let auth = SshAuth::Password(password.to_string());
    let host_key = SshHostKey::PinnedSha256(fingerprint.clone());
    let session = connect_russh(host, port, username, &auth, &host_key, timeout)
        .await
        .map_err(|e| format!("Password SSH login failed: {e}"))?;

    let cmd_str = shell_command(&authorize_key_script(public_key.trim()), false);

    let (exit_code, _, stderr) = execute_russh_cmd(&session, &cmd_str)
        .await
        .map_err(|e| format!("Failed to install SSH key: {e}"))?;

    if exit_code != 0 {
        let err = String::from_utf8_lossy(&stderr);
        return Err(format!("Key install exited with {exit_code}: {err}"));
    }

    Ok(fingerprint)
}

/// Wraps `script` for the remote login shell, which is not necessarily POSIX.
pub(super) fn shell_command(script: &str, sudo: bool) -> String {
    let command = if sudo {
        sh! { cmd("sudo", "-n", "sh", "-c", rust!(script)); }
    } else {
        sh! { cmd("sh", "-c", rust!(script)); }
    };
    command.build_str()
}

fn authorize_key_script(public_key: &str) -> String {
    const SSH_DIR: &str = "$HOME/.ssh";
    const AUTHORIZED_KEYS: &str = "$HOME/.ssh/authorized_keys";
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let line = format!("{public_key}\n");

    sh! {
        ir!(cli.dir(SSH_DIR).create());
        ir!(cli.file(SSH_DIR).chmod(FileMode::OwnerReadWriteExecute));
        if !raw!(cli.file(AUTHORIZED_KEYS).contains_line(public_key))
            .stderr(OutputTarget::Null)
        {
            ir!(cli.file(AUTHORIZED_KEYS).append(line.as_str()));
        }
        ir!(cli.file(AUTHORIZED_KEYS).chmod(FileMode::OwnerReadWrite));
    }
    .build_str()
}

fn probe_via_agent(server: &Server) -> ServerProbe {
    ServerProbe {
        via: "agent",
        host_fingerprint: server.host_fingerprint.clone(),
        os_info: server.os_info.clone().unwrap_or_else(|| "agent".to_string()),
        docker_version: server.docker_version.clone(),
        agent_version: server.agent_version.clone(),
        fallback_reason: None,
    }
}

pub async fn probe_raw_ssh(
    host: &str,
    port: i32,
    username: &str,
    key: &SshKey,
    host_fingerprint: Option<&str>,
) -> Result<ServerProbe, String> {
    let port = u16::try_from(port).map_err(|_| "Invalid SSH port".to_string())?;
    let timeout = Duration::from_secs(10);

    let fingerprint = match pinned_fingerprint(host_fingerprint) {
        Some(pinned) => pinned,
        None => capture_fingerprint(host, port, timeout).await?,
    };

    let auth = build_auth(key);
    let host_key = SshHostKey::PinnedSha256(fingerprint.clone());
    let session = connect_russh(host, port, username, &auth, &host_key, timeout)
        .await
        .map_err(connect_error)?;

    let dummy_exec = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&dummy_exec);
    let steps = sh! {
        ir!(cli.system().distribution());
        if raw!(cli.has_command("docker")) {
            ir!(cli.system().tool_version("docker"));
        } else {
            echo("none");
        }
    };
    let probe_script = shell_command(&steps.build_str(), false);

    let (exit_code, stdout, stderr) = execute_russh_cmd(&session, &probe_script)
        .await
        .map_err(|e| format!("Remote command failed: {e}"))?;

    if exit_code != 0 {
        let err = String::from_utf8_lossy(&stderr);
        return Err(format!("Probe exited with {exit_code}: {err}"));
    }

    let (os_info, docker_version) = parse_probe(&String::from_utf8_lossy(&stdout));

    Ok(ServerProbe {
        via: "ssh",
        host_fingerprint: Some(fingerprint),
        os_info,
        docker_version,
        agent_version: None,
        fallback_reason: None,
    })
}

/// Reads `/etc/os-release` followed by the Docker version (or `none`) on the last line.
fn parse_probe(output: &str) -> (String, Option<String>) {
    let os_info = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("PRETTY_NAME="))
        .map_or("unknown", |name| name.trim_matches(['"', '\'']))
        .to_string();
    let docker_version = output
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .filter(|line| *line != "none")
        .map(str::to_string);

    (os_info, docker_version)
}

async fn probe_via_ssh(server: &Server, key: &SshKey) -> Result<ServerProbe, String> {
    let fingerprint = trusted_host_key(server).await?;
    probe_raw_ssh(&server.host, server.port, &server.username, key, Some(&fingerprint)).await
}

pub async fn setup_server_stream(
    server: &Server,
    key: &SshKey,
    stream_tx: Option<mpsc::Sender<ExecStreamEvent>>,
) -> Result<ServerProbe, String> {
    let port = u16::try_from(server.port).map_err(|_| "Invalid SSH port".to_string())?;
    let timeout = Duration::from_secs(15);

    emit_log(
        stream_tx.as_ref(),
        &format!("==> Connecting to {}@{}:{}...\n", server.username, server.host, port),
    )
    .await;

    let fingerprint = trusted_host_key(server).await?;

    let auth = build_auth(key);
    let host_key = SshHostKey::PinnedSha256(fingerprint.clone());
    let session = connect_russh(&server.host, port, &server.username, &auth, &host_key, timeout)
        .await
        .map_err(connect_error)?;

    let dummy_exec = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&dummy_exec);

    let prerequisites = HostTool::REQUIRED
        .into_iter()
        .flat_map(|tool| tool.install_steps(&cli))
        .collect::<Vec<_>>();
    let steps = sh! {
        echo("==> Checking prerequisites (curl, git, ssh, openssl, tar, unzip)...");
        ir!(prerequisites);

        echo("==> Checking Docker installation...");
        if !raw!(cli.has_command("docker")) {
            echo("==> Installing Docker via https://get.docker.com...");
            ir!(cli.shell_installer("https://get.docker.com"));
            echo("==> Enabling & starting Docker service...");
            if raw!(cli.has_command("systemctl")) {
                ir!(cli.service("docker").enable().now());
            }
        } else {
            echo("==> Docker already installed.");
        }

        echo("==> Verifying OS & Docker...");
        ir!(cli.system().distribution());
        if raw!(cli.has_command("docker")) {
            ir!(cli.system().tool_version("docker"));
        } else {
            echo("none");
        }
    };

    let mut steps = steps.build_str();
    if server.needs_sudo() {
        steps.push('\n');
        steps.push_str(&join_docker_group_script(&server.username));
    }
    let script = shell_command(&format!("set -e\n{steps}"), server.needs_sudo());

    let limit = laravel::config().section::<Timeouts>().ssh_setup();
    let (exit_code, stdout, stderr) = tokio::time::timeout(
        limit,
        execute_russh_cmd_stream(&session, &script, b"", stream_tx.as_ref()),
    )
    .await
    .map_err(|_| format!("Server setup timed out after {}s.", limit.as_secs()))?
    .map_err(|e| format!("Setup command failed: {e}"))?;

    if exit_code != 0 {
        // Only the last line: the whole output is in the log file, and this text is stored in the database.
        let err = String::from_utf8_lossy(&stderr);
        let last = err
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default();
        return Err(format!("Setup exited with {exit_code}: {}", last.trim()));
    }

    // One script each, so a failed download costs only that tool.
    for tool in HostTool::OPTIONAL {
        let script = shell_command(
            &format!("set -e\n{}", tool.install_steps(&cli).build_str()),
            server.needs_sudo(),
        );
        let installed = tokio::time::timeout(
            limit,
            execute_russh_cmd_stream(&session, &script, b"", stream_tx.as_ref()),
        )
        .await;
        if !matches!(installed, Ok(Ok((0, _, _)))) {
            let warning = format!(
                "==> Warning: {} could not be installed on this server.\n",
                tool.program()
            );
            emit_log(stream_tx.as_ref(), &warning).await;
        }
    }

    let agent_version = install_agent_or_log(&session, server, stream_tx.as_ref()).await;

    let (os_info, docker_version) = parse_probe(&String::from_utf8_lossy(&stdout));

    Ok(ServerProbe {
        via: "ssh",
        host_fingerprint: Some(fingerprint),
        os_info,
        docker_version,
        agent_version,
        fallback_reason: None,
    })
}

/// Terminals and the Docker socket forward run as the SSH user itself, without sudo.
fn join_docker_group_script(username: &str) -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    sh! {
        if !raw!(cli.system().add_user_to_group(username, "docker")) {
            echo("==> Warning: could not add the SSH user to the docker group; container terminals will not work.");
        }
    }
    .build_str()
}

async fn install_agent_or_log(
    session: &os::ssh::RusshSession,
    server: &Server,
    stream_tx: Option<&mpsc::Sender<ExecStreamEvent>>,
) -> Option<String> {
    let deadline = tokio::time::Instant::now() + laravel::config().section::<Timeouts>().agent_install();
    match ssh_agent::install_until(session, server, stream_tx, Some(deadline)).await {
        Ok(installed) => {
            emit_log(
                stream_tx,
                &format!("==> Agent {} ({}) installed.\n", installed.version, installed.arch),
            )
            .await;
            Some(installed.version)
        }
        Err(err) => {
            emit_log(
                stream_tx,
                &format!("==> Agent install skipped: {err}. SSH remains the transport.\n"),
            )
            .await;
            None
        }
    }
}

pub async fn probe_server(server: &Server, key: Option<&SshKey>) -> Result<ServerProbe, String> {
    let mut agent_err: Option<String> = None;

    if server.transport != ServerTransport::Ssh {
        if agent::is_live(server) {
            return Ok(probe_via_agent(server));
        }

        let err = "Agent not connected".to_string();
        if server.transport == ServerTransport::Agent {
            return Err(err);
        }
        agent_err = Some(err);
    }

    let key = key.ok_or_else(|| match agent_err.as_deref() {
        Some(err) => format!("{err}; no SSH key for fallback"),
        None => "No SSH key attached to this server".to_string(),
    })?;

    let mut probe = probe_via_ssh(server, key).await?;
    probe.fallback_reason = agent_err;
    Ok(probe)
}

#[cfg(test)]
#[path = "ssh_test.rs"]
mod tests;
