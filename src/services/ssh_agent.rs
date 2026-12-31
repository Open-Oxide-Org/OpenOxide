use std::time::Duration;

use agent_proto::EndpointId;
use laravel::model::update;
use os::OsCli;
use os::archive::tar::{TarCompression, TarOverwritePolicy};
use os::exec::script::IntoCommand;
use os::exec::script::dsl::OutputTarget;
use os::exec::{CommandExecutor, ExecStreamEvent, LocalExecutor};
use os::file::FileMode;
use os::ssh::{RusshSession, connect_russh, execute_russh_cmd_stream};
use sh_macros::sh;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::config::agent::Agent;
use crate::models::{AgentRelease, Server, SshKey};
use crate::services::agent::{self, identity, releases};
use crate::services::server::host_tools::TOOLBOX_CONTAINER;
use crate::services::ssh::{build_auth, connect_error, shell_command, trusted_host_key};

const SERVICE: &str = "openoxide-host";
pub(crate) const UNIT: &str = include_str!("../../deploy/openoxide-host.service");
const UNIT_PATH: &str = "/etc/systemd/system/openoxide-host.service";
const BINARY_PATH: &str = "/usr/local/bin/openoxide-host";
const ENV_PATH: &str = "/etc/openoxide/agent.env";
/// Written by the host from its key; see `host_runner::identity`.
const IDENTITY_PATH: &str = "/var/lib/openoxide/identity.pub";
const IDENTITY_KEY_PATH: &str = "/var/lib/openoxide/identity.key";
/// The host writes its identity moments after systemd reports it started.
const IDENTITY_ATTEMPTS: u32 = 20;
// The env file is never restored: its panel address must match what the panel holds now.
const PREVIOUS_BINARY_PATH: &str = "/usr/local/bin/openoxide-host.prev";
const PREVIOUS_UNIT_PATH: &str = "/etc/systemd/system/openoxide-host.service.prev";
/// Printed when an install replaces a different binary, so a failure is worth rolling back.
const REPLACED_MARKER: &str = "openoxide-binary-replaced";

// Left behind by installs that ran the host in a Docker container.
const LEGACY_CONTAINER: &str = "openoxide-agent";
const LEGACY_IMAGE: &str = "ghcr.io/openoxide/agent:latest";
const LEGACY_BIN_DIR: &str = "/var/lib/openoxide/bin";
const MIGRATED_MARKER: &str = "/var/lib/openoxide/.migrated-to-systemd";

pub struct Installed {
    pub version: String,
    pub arch: String,
}

pub async fn connect(server: &Server, key: &SshKey) -> Result<RusshSession, String> {
    let port = u16::try_from(server.port).map_err(|_| "Invalid SSH port".to_string())?;
    let timeout = Duration::from_secs(15);

    let fingerprint = trusted_host_key(server).await?;

    connect_russh(
        &server.host,
        port,
        &server.username,
        &build_auth(key),
        &os::exec::SshHostKey::PinnedSha256(fingerprint),
        timeout,
    )
    .await
    .map_err(connect_error)
}

/// Installs or refreshes `openoxide-host` as a systemd service, replacing a legacy container.
pub async fn install(
    session: &RusshSession,
    server: &Server,
    stream: Option<&mpsc::Sender<ExecStreamEvent>>,
) -> Result<Installed, String> {
    install_until(session, server, stream, None).await
}

/// Like [`install`], giving up at `deadline`. A build already activated by then is still rolled back.
pub async fn install_until(
    session: &RusshSession,
    server: &Server,
    stream: Option<&mpsc::Sender<ExecStreamEvent>>,
    deadline: Option<Instant>,
) -> Result<Installed, String> {
    let Staged {
        release,
        arch,
        before,
        was_live,
        replaced,
    } = within(deadline, stage(session, server, stream)).await?;

    let activated = within(deadline, async {
        run_as_root(
            session,
            server,
            &write_unit_script(),
            UNIT.as_bytes(),
            stream,
            Duration::from_secs(60),
        )
        .await?;
        run_as_root(
            session,
            server,
            &cutover_script(),
            b"",
            stream,
            Duration::from_secs(600),
        )
        .await?;

        record_identity(session, server, stream).await?;

        let wait = *laravel::config().section::<Agent>().recovery_wait;
        if was_live && !agent::wait_for_release(server.id, before.agent_connected_at, &release, wait).await {
            return Err(format!(
                "openoxide-host {} did not reconnect within {}s",
                release.version,
                wait.as_secs()
            ));
        }
        Ok(())
    })
    .await;

    if let Err(reason) = activated {
        if !replaced {
            return Err(reason);
        }
        emit_log(stream, &format!("==> {reason}; restoring the previous host...\n")).await;
        let restored = rollback(session, server, stream).await;
        hold(server, Some(release.version)).await?;
        return Err(match restored {
            Ok(()) => format!("{reason}. Rolled back to the previous openoxide-host."),
            Err(error) => format!("{reason}. Rollback failed: {error}"),
        });
    }

    hold(server, None).await?;
    Ok(Installed {
        version: release.version,
        arch,
    })
}

/// Pairs the server with the key its host made, read over the SSH session that installed it. A
/// panel that does not listen pairs nothing: the host has nowhere to dial.
async fn record_identity(
    session: &RusshSession,
    server: &Server,
    stream: Option<&mpsc::Sender<ExecStreamEvent>>,
) -> Result<(), String> {
    if releases::panel_address_for(server).is_none() {
        return Ok(());
    }
    let mut attempt = 0;
    let endpoint_id = loop {
        attempt += 1;
        let read = run_as_root(
            session,
            server,
            &read_identity_script(),
            b"",
            None,
            Duration::from_secs(30),
        )
        .await;
        let parsed = read.and_then(|(stdout, _)| {
            String::from_utf8_lossy(&stdout)
                .trim()
                .parse::<EndpointId>()
                .map_err(|error| format!("openoxide-host wrote no usable identity: {error}"))
        });
        match parsed {
            Ok(id) => break id,
            Err(error) if attempt >= IDENTITY_ATTEMPTS => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    };
    let mut current = Server::query()
        .find_or_fail(server.id)
        .await
        .map_err(|e| e.to_string())?;
    agent::pair(&mut current, &endpoint_id.to_string())
        .await
        .map_err(|e| e.to_string())?;
    emit_log(stream, "==> Paired with the host's identity.\n").await;
    Ok(())
}

fn read_identity_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);

    sh! {
        ir!(cli.file(IDENTITY_PATH).read());
    }
    .build_str()
}

struct Staged {
    release: AgentRelease,
    arch: String,
    before: Server,
    was_live: bool,
    replaced: bool,
}

async fn within<T>(deadline: Option<Instant>, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, work)
            .await
            .unwrap_or_else(|_| Err("the install timed out".to_string())),
        None => work.await,
    }
}

/// Puts the configuration and the new binary on the host without restarting anything.
async fn stage(
    session: &RusshSession,
    server: &Server,
    stream: Option<&mpsc::Sender<ExecStreamEvent>>,
) -> Result<Staged, String> {
    let token = agent::bearer_token(server).ok_or("Server has no agent token yet")?;
    let arch = remote_arch(session).await?;
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    releases::publish_staged(&root, &arch)
        .await
        .map_err(|e| format!("Could not publish the staged openoxide-host build: {e}"))?;
    let release = releases::latest_for(&arch)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            format!("No openoxide-host binary published for {arch}; run `scripts/release-host.sh {arch}` first")
        })?;

    let binary = laravel::storage::disk(&release.disk)
        .map_err(|e| format!("Failed to open agent disk '{}': {e}", release.disk))?
        .get_with_limit(&release.storage_path, 128 * 1024 * 1024)
        .await
        .map_err(|e| {
            format!(
                "Failed to read published openoxide-host binary '{}': {e}",
                release.storage_path
            )
        })?;

    let panel = identity::panel_env(server).await?;
    match panel.as_ref().map(|panel| panel.addrs.as_str()) {
        None => {
            emit_log(
                stream,
                "==> Warning: OPENOXIDE_IROH_BIND is not set, so the host cannot dial the panel. Set it (and OPENOXIDE_PUBLIC_URL to a reachable address); SSH remains the transport meanwhile.\n",
            )
            .await;
        }
        Some(address)
            if is_loopback_host(address.rsplit_once(':').map_or(address, |(host, _)| host))
                && !is_loopback_host(&server.host)
                && !server.host.eq_ignore_ascii_case("host.docker.internal") =>
        {
            tracing::warn!(server_id = server.id, %address, "Panel address points to loopback; the remote host cannot reach it");
            emit_log(
                stream,
                &format!("==> Warning: the panel address {address} is loopback, so {} cannot dial it directly; set OPENOXIDE_PUBLIC_URL (or OPENOXIDE_IROH_PUBLIC) to a reachable address.\n", server.host),
            )
            .await;
        }
        Some(_) => {}
    }

    run_as_root(
        session,
        server,
        &preflight_script(),
        b"",
        stream,
        Duration::from_secs(30),
    )
    .await?;

    let allow_shell = laravel::config().section::<Agent>().allow_shell;
    let env_file = host_env_file(&token, panel.as_ref(), allow_shell);
    run_as_root(
        session,
        server,
        &prepare_env_script(),
        env_file.as_bytes(),
        stream,
        Duration::from_secs(30),
    )
    .await?;

    // Only a host that is connected now proves the panel is reachable, so only then can a missing
    // reconnect be blamed on the new build.
    let before = Server::query()
        .find_or_fail(server.id)
        .await
        .map_err(|e| e.to_string())?;
    let was_live = agent::is_live(&before);

    let (uploaded, _) = run_as_root(
        session,
        server,
        &upload_binary_script(&release.sha256),
        &binary,
        stream,
        Duration::from_secs(120),
    )
    .await?;
    let replaced = String::from_utf8_lossy(&uploaded).contains(REPLACED_MARKER);

    Ok(Staged {
        release,
        arch,
        before,
        was_live,
        replaced,
    })
}

/// Replaces only the binary of an installed host and restarts it: the token, identity and unit stay
/// as they are. A build that does not dial back is rolled back and held.
pub async fn swap_binary(
    session: &RusshSession,
    server: &Server,
    release: &AgentRelease,
    binary: &[u8],
) -> Result<(), String> {
    let before = Server::query()
        .find_or_fail(server.id)
        .await
        .map_err(|e| e.to_string())?;
    let (uploaded, _) = run_as_root(
        session,
        server,
        &upload_binary_script(&release.sha256),
        binary,
        None,
        Duration::from_secs(180),
    )
    .await?;
    let replaced = String::from_utf8_lossy(&uploaded).contains(REPLACED_MARKER);

    let activated = async {
        run_as_root(
            session,
            server,
            &restart_verified_script(),
            b"",
            None,
            Duration::from_secs(60),
        )
        .await?;
        let wait = *laravel::config().section::<Agent>().recovery_wait;
        if !agent::wait_for_release(server.id, before.agent_connected_at, release, wait).await {
            return Err(format!(
                "openoxide-host {} did not reconnect within {}s",
                release.version,
                wait.as_secs()
            ));
        }
        Ok(())
    }
    .await;

    if let Err(reason) = activated {
        if !replaced {
            return Err(reason);
        }
        let restored = rollback(session, server, None).await;
        hold(server, Some(release.version.clone())).await?;
        return Err(match restored {
            Ok(()) => format!("{reason}. Rolled back to the previous openoxide-host."),
            Err(error) => format!("{reason}. Rollback failed: {error}"),
        });
    }

    hold(server, None).await
}

/// Restores the binary and unit the last upgrade replaced, then restarts the service.
pub async fn rollback(
    session: &RusshSession,
    server: &Server,
    stream: Option<&mpsc::Sender<ExecStreamEvent>>,
) -> Result<(), String> {
    run_as_root(
        session,
        server,
        &rollback_script(),
        b"",
        stream,
        Duration::from_secs(60),
    )
    .await?;
    Ok(())
}

/// Keeps automatic updates away from `version` on this server, or lifts the hold with `None`.
pub async fn hold(server: &Server, version: Option<String>) -> Result<(), String> {
    let mut server = Server::query()
        .find_or_fail(server.id)
        .await
        .map_err(|e| e.to_string())?;
    update!(server {
        agent_held_version: version
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// The unit's `systemctl is-active` state, or `None` when the unit or the binary is missing.
pub async fn service_state(session: &RusshSession, server: &Server) -> Result<Option<String>, String> {
    let (stdout, _) = run_as_root(session, server, &state_script(), b"", None, Duration::from_secs(30)).await?;
    let state = String::from_utf8_lossy(&stdout).trim().to_string();

    Ok((state != "missing" && !state.is_empty()).then_some(state))
}

pub async fn restart(
    session: &RusshSession,
    server: &Server,
    stream: Option<&mpsc::Sender<ExecStreamEvent>>,
) -> Result<(), String> {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let steps = OsCli::new(&executor).service(SERVICE).restart();
    run_as_root(
        session,
        server,
        &steps.build_str(),
        b"",
        stream,
        Duration::from_secs(60),
    )
    .await?;
    Ok(())
}

pub async fn uninstall(session: &RusshSession, server: &Server) -> Result<(), String> {
    run_as_root(session, server, &uninstall_script(), b"", None, Duration::from_secs(60)).await?;
    Ok(())
}

/// `/etc/openoxide/agent.env`: what systemd passes to `openoxide-host`.
pub(crate) fn host_env_file(token: &str, panel: Option<&identity::PanelEnv>, allow_shell: bool) -> String {
    let mut env = format!("OPENOXIDE_TOKEN={token}\n");
    if let Some(panel) = panel {
        env.push_str(&format!(
            "OPENOXIDE_PANEL_ID={}\nOPENOXIDE_PANEL_ADDRS={}\nOPENOXIDE_IROH_RELAY={}\n",
            panel.id, panel.addrs, panel.relay
        ));
        if let Some(url) = &panel.relay_url {
            env.push_str(&format!("OPENOXIDE_PANEL_RELAY={url}\n"));
        }
    }
    if allow_shell {
        env.push_str("OPENOXIDE_ALLOW_SHELL=1\n");
    }
    env
}

/// Fails before anything on the host changes, so a legacy container keeps running.
fn preflight_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let no_systemd = fail("openoxide-host needs systemd, which is not running on this server");

    sh! {
        if !raw!(cli.dir("/run/systemd/system").exists()) {
            ir!(no_systemd);
        }
    }
    .build_str()
}

fn prepare_env_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);

    sh! {
        echo("==> Installing OpenOxide host...");
        ir!(cli.dir("/var/lib/openoxide").create());
        ir!(cli.dir("/etc/openoxide").create());
        ir!(cli.dir("/opt/openoxide").create());
        ir!(cli.file(ENV_PATH).write_stdin().atomic().mode(FileMode::OwnerReadWrite));
    }
    .build_str()
}

fn upload_binary_script(sha256: &str) -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let staged = format!("{BINARY_PATH}.new");
    let staged = staged.as_str();

    sh! {
        echo("==> Uploading openoxide-host over SSH...");
        ir!(cli.dir("/usr/local/bin").create());
        ir!(cli.file(staged).write_stdin());
        ir!(cli.file(staged).verify_sha256(sha256));
        ir!(cli.file(staged).chmod(FileMode::OwnerAllGroupReadExecuteWorldReadExecute));
        // A crashed host is not worth keeping: `.prev` stays the last build that was running.
        if raw!(cli.file(BINARY_PATH).exists()) {
            if !raw!(cli.file(BINARY_PATH).verify_sha256(sha256))
                .stdout(OutputTarget::Null)
                .stderr(OutputTarget::Null)
            {
                echo(rust!(REPLACED_MARKER));
                if raw!(cli.service(SERVICE).running()).stdout(OutputTarget::Null) {
                    ir!(cli.file(BINARY_PATH).copy(PREVIOUS_BINARY_PATH).force(false).preserve(true));
                    if raw!(cli.file(UNIT_PATH).exists()) {
                        ir!(cli.file(UNIT_PATH).copy(PREVIOUS_UNIT_PATH).force(false).preserve(true));
                    }
                }
            }
        }
        ir!(cli.file(staged).move_to(BINARY_PATH));
    }
    .build_str()
}

fn restart_verified_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let verify_running = verify_running_steps();

    sh! {
        ir!(cli.service(SERVICE).restart());
        ir!(verify_running);
    }
    .build_str()
}

fn write_unit_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);

    sh! {
        echo("==> Installing the systemd unit...");
        ir!(cli.file(UNIT_PATH).write_stdin().atomic().mode(FileMode::OwnerReadWriteGroupReadWorldRead));
        ir!(cli.service_api().daemon_reload());
    }
    .build_str()
}

/// The container saw `LEGACY_BIN_DIR` as `/opt/openoxide`, so deploy files move to the real path once.
/// The container must be gone before the service starts: both listen on the same port.
fn cutover_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let copy_legacy_data = ["apps", "compose", "db"].map(copy_legacy_dir).join("\n");
    let verify_running = verify_running_steps();
    let legacy_host = format!("{LEGACY_BIN_DIR}/openoxide-host");
    let legacy_agent = format!("{LEGACY_BIN_DIR}/openoxide-agent");

    sh! {
        if !raw!(cli.file(MIGRATED_MARKER).exists()) {
            ir!(copy_legacy_data);
            ir!(cli.file(MIGRATED_MARKER).write(""));
        }
        if raw!(cli.has_command("docker")) {
            if raw!(cli.docker().containers().inspect_cmd(LEGACY_CONTAINER))
                .stdout(OutputTarget::Null)
                .stderr(OutputTarget::Null)
            {
                echo("==> Removing the legacy host container...");
                ir!(cli.docker().containers().rm(LEGACY_CONTAINER).force());
            }
            if raw!(cli.docker().containers().inspect_cmd(TOOLBOX_CONTAINER))
                .stdout(OutputTarget::Null)
                .stderr(OutputTarget::Null)
            {
                if raw!(cli.docker().containers().rm(TOOLBOX_CONTAINER).force()) {
                    echo("==> Removed the unused toolbox container.");
                }
            }
        }

        echo("==> Starting openoxide-host service...");
        ir!(cli.service(SERVICE).enable());
        ir!(cli.service(SERVICE).restart());
        ir!(verify_running);

        ir!(cli.file(legacy_host.as_str()).delete());
        ir!(cli.file(legacy_agent.as_str()).delete());
        if raw!(cli.has_command("docker")) {
            if raw!(cli.docker().images().inspect_cmd(LEGACY_IMAGE)).stdout(OutputTarget::Null).stderr(OutputTarget::Null) {
                if raw!(cli.docker().images().rm(LEGACY_IMAGE)) {
                    echo("==> Removed the legacy helper image.");
                }
            }
        }
        echo("==> Host service started.");
    }
    .build_str()
}

/// `cp -n` exits non-zero on skipped files in some coreutils releases; tar does not.
fn copy_legacy_dir(name: &str) -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let source = format!("{LEGACY_BIN_DIR}/{name}");
    let source = source.as_str();
    let target = format!("/opt/openoxide/{name}");
    let target = target.as_str();

    sh! {
        if raw!(cli.dir(source).exists()) {
            ir!(cli.dir(target).create());
            pipe!(
                raw!(cli
                    .archive("-")
                    .tar()
                    .compression(TarCompression::None)
                    .create()
                    .entry_from(source, ".")),
                raw!(cli
                    .archive("-")
                    .tar()
                    .compression(TarCompression::None)
                    .extract_to(target)
                    .overwrite_policy(TarOverwritePolicy::SkipExisting))
            );
        }
    }
    .build_str()
}

fn verify_running_steps() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);

    sh! {
        sleep(5);
        if !raw!(cli.service(SERVICE).running()).stdout(OutputTarget::Null) {
            raw!(cli.service(SERVICE).logs(50)).to_stderr();
            exit(1);
        }
    }
    .build_str()
}

fn rollback_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let no_previous = fail("No previous openoxide-host is saved on this server");
    // Copied beside the target first, so the swap is atomic and `.prev` survives a second rollback.
    let staged = format!("{BINARY_PATH}.new");
    let staged = staged.as_str();
    let verify_running = verify_running_steps();

    sh! {
        if !raw!(cli.file(PREVIOUS_BINARY_PATH).exists()) {
            ir!(no_previous);
        }
        echo("==> Restoring the previous openoxide-host...");
        ir!(cli.file(PREVIOUS_BINARY_PATH).copy(staged).force(false).preserve(true));
        ir!(cli.file(staged).move_to(BINARY_PATH));
        if raw!(cli.file(PREVIOUS_UNIT_PATH).exists()) {
            ir!(cli.file(PREVIOUS_UNIT_PATH).copy(UNIT_PATH).force(false).preserve(true));
        }
        ir!(cli.service_api().daemon_reload());
        ir!(cli.service(SERVICE).restart());
        ir!(verify_running);
    }
    .build_str()
}

fn state_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);

    sh! {
        if raw!(cli.file(UNIT_PATH).exists()) && raw!(cli.file(BINARY_PATH).exists()) {
            ir!(cli.service(SERVICE).running().non_fatal());
        } else {
            echo("missing");
        }
    }
    .build_str()
}

/// Removes the service only; modules, Traefik and app data stay.
fn uninstall_script() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let legacy_binary = format!("{LEGACY_BIN_DIR}/openoxide-host");

    sh! {
        if raw!(cli.file(UNIT_PATH).exists()) {
            ir!(cli.service(SERVICE).disable().now());
            ir!(cli.file(UNIT_PATH).delete());
            ir!(cli.service_api().daemon_reload());
        }
        ir!(cli.file(BINARY_PATH).delete());
        ir!(cli.file(ENV_PATH).delete());
        ir!(cli.file(IDENTITY_KEY_PATH).delete());
        ir!(cli.file(IDENTITY_PATH).delete());
        ir!(cli.file(legacy_binary.as_str()).delete());
        ir!(cli.file(PREVIOUS_BINARY_PATH).delete());
        ir!(cli.file(PREVIOUS_UNIT_PATH).delete());
        // Only when empty: anything an operator added there is theirs.
        if raw!(cli.dir("/etc/openoxide").remove_if_empty()).stderr(OutputTarget::Null) {
            echo("==> Removed the empty configuration directory.");
        }
        if raw!(cli.has_command("docker")) {
            if raw!(cli.docker().containers().inspect_cmd(LEGACY_CONTAINER))
                .stdout(OutputTarget::Null)
                .stderr(OutputTarget::Null)
            {
                ir!(cli.docker().containers().rm(LEGACY_CONTAINER).force());
            }
        }
    }
    .build_str()
}

fn fail(message: &str) -> String {
    sh! {
        echo(rust!(message)).to_stderr();
        exit(1);
    }
    .build_str()
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    trimmed.eq_ignore_ascii_case("localhost") || trimmed == "127.0.0.1" || trimmed == "::1"
}

pub(super) async fn emit_log(tx: Option<&mpsc::Sender<ExecStreamEvent>>, msg: &str) {
    if let Some(tx) = tx {
        let _ = tx.send(ExecStreamEvent::Stdout(msg.as_bytes().to_vec())).await;
    }
}

fn arch_command() -> String {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    OsCli::new(&executor).system().arch().build_str()
}

async fn remote_arch(session: &RusshSession) -> Result<String, String> {
    let (code, stdout, _) = execute_russh_cmd_stream(session, &arch_command(), b"", None)
        .await
        .map_err(|e| format!("Could not detect architecture: {e}"))?;
    let machine = String::from_utf8_lossy(&stdout).trim().to_string();

    match (code, machine.as_str()) {
        (0, "x86_64" | "amd64") => Ok("x86_64".into()),
        (0, "aarch64" | "arm64") => Ok("aarch64".into()),
        _ => Err(format!("Unsupported architecture: {machine}")),
    }
}

async fn run_as_root(
    session: &RusshSession,
    server: &Server,
    steps: &str,
    stdin: &[u8],
    stream: Option<&mpsc::Sender<ExecStreamEvent>>,
    timeout: Duration,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let script = shell_command(&format!("set -e\n{steps}"), server.needs_sudo());

    let (code, stdout, stderr) =
        tokio::time::timeout(timeout, execute_russh_cmd_stream(session, &script, stdin, stream))
            .await
            .map_err(|_| format!("Agent command timed out after {}s", timeout.as_secs()))?
            .map_err(|e| format!("Agent command failed: {e}"))?;

    if code != 0 {
        return Err(format!(
            "Agent command exited with {code}: {}",
            String::from_utf8_lossy(&stderr).trim()
        ));
    }
    Ok((stdout, stderr))
}

#[cfg(test)]
#[path = "ssh_agent_test.rs"]
mod tests;
