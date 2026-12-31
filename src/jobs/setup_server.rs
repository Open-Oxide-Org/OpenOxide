use std::time::Duration;

use builder::LineSplitter;
use laravel::model::update;
use laravel::queue::{Queueable, job};
use os::exec::ExecStreamEvent;
use os::exec::MAX_CAPTURED_BYTES;
use tokio::sync::mpsc;

use crate::actions::server_leases;
use crate::config::timeouts::Timeouts;
use crate::events::AuditRecorded;
use crate::listeners;
use crate::models::{ProxyStatus, Server, ServerSetup, ServerSetupStatus, ServerStatus, SshKey, User};
use crate::services::log_files::{self, LogKind};
use crate::services::log_watch;
use crate::services::{agent, proxy, server, ssh, swarm};

const AGENT_CONNECT_WAIT: Duration = Duration::from_secs(25);
/// Counted into `Timeouts::setup_job`.
const SWARM_WAIT: Duration = Duration::from_secs(60);
const TRAEFIK_WAIT: Duration = Duration::from_secs(150);
/// How long past the job's timeout an unfinished setup is taken to be lost with its job.
const STALE_SETUP_GRACE: u64 = 420;

pub async fn expire_stale_setups() -> laravel::Result<()> {
    let stale = ServerSetup::query()
        .filter(
            ServerSetup::status.is_in([ServerSetupStatus::Queued, ServerSetupStatus::Running])
                & ServerSetup::updated_at.lt(agent::seconds_ago(job_seconds() + STALE_SETUP_GRACE)),
        )
        .get()
        .await?;
    if stale.is_empty() {
        return Ok(());
    }
    update!(ServerSetup::query().filter(
        ServerSetup::id.is_in(stale.iter().map(|setup| setup.id).collect::<Vec<_>>())
            & ServerSetup::status.is_in([ServerSetupStatus::Queued, ServerSetupStatus::Running])
    ) {
        status: ServerSetupStatus::Failed,
        message: Some("Setup did not finish in time."),
        finished_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;
    for setup in stale {
        listeners::setup_changed(setup.server_id).await;
    }

    Ok(())
}

fn job_seconds() -> u64 {
    laravel::config().section::<Timeouts>().setup_job().as_secs()
}

#[derive(Queueable)]
pub struct SetupServer {
    pub setup_id: u64,
}

#[job(timeout = laravel::config().section::<Timeouts>().setup_job())]
impl SetupServer {
    pub async fn handle(self) -> laravel::Result<()> {
        let claimed = update!(ServerSetup::query().filter(
            ServerSetup::id.eq(self.setup_id) & ServerSetup::status.eq(ServerSetupStatus::Queued)
        ) {
            status: ServerSetupStatus::Running,
            updated_at: laravel::now(),
        })
        .await?;
        if claimed == 0 {
            return Ok(());
        }

        let mut setup = ServerSetup::query().find_or_fail(self.setup_id).await?;
        let server_id = setup.server_id;
        listeners::setup_changed(server_id).await;
        let lease = job_seconds().cast_signed() + 30;
        match server_leases::holding(server_id, lease, self.set_up(&mut setup)).await? {
            Some(result) => result,
            None => {
                let message = "Another operation is running on this server. Retry when it finishes.";
                finish(&mut setup, ServerSetupStatus::Failed, message).await
            }
        }
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        let mut setup = ServerSetup::query().find_or_fail(self.setup_id).await?;
        if setup.status.is_finished() {
            return Ok(());
        }

        finish(&mut setup, ServerSetupStatus::Failed, &format!("Setup failed: {error}")).await
    }
}

impl SetupServer {
    async fn set_up(&self, setup: &mut ServerSetup) -> laravel::Result<()> {
        let mut server = Server::query().find_or_fail(setup.server_id).await?;
        let user = User::query().find_or_fail(setup.user_id).await?;
        let Some(key_id) = server.ssh_key_id else {
            return finish(setup, ServerSetupStatus::Failed, "Server has no SSH key assigned.").await;
        };
        let key = SshKey::query().find_or_fail(key_id).await?;

        let (tx, mut rx) = mpsc::channel::<ExecStreamEvent>(128);
        let mut streamed = SetupOutput::default();
        let record = async {
            let mut saved = 0;
            while let Some(event) = rx.recv().await {
                streamed.push(event);
                while let Ok(event) = rx.try_recv() {
                    streamed.push(event);
                }
                if streamed.text.len() > saved {
                    save_output(setup, &streamed.text).await?;
                    saved = streamed.text.len();
                }
            }
            Ok::<(), laravel::Error>(())
        };
        let (outcome, recorded) = tokio::join!(ssh::setup_server_stream(&server, &key, Some(tx)), record);
        recorded?;
        let mut output = streamed.finish();
        save_output(setup, &output).await?;

        let probe = match outcome {
            Ok(probe) => probe,
            Err(error) => {
                update!(server {
                    status: ServerStatus::Offline,
                    last_checked_at: Some(laravel::now()),
                })
                .await?;
                output.push_str(&format!("==> Setup failed: {error}\n"));
                save_output(setup, &output).await?;
                return finish(setup, ServerSetupStatus::Failed, &error).await;
            }
        };

        let docker = probe
            .docker_version
            .clone()
            .unwrap_or_else(|| "Docker ready".to_string());
        update!(server {
            status: ServerStatus::Online,
            host_fingerprint: probe.host_fingerprint,
            os_info: Some(probe.os_info),
            docker_version: probe.docker_version,
            last_checked_at: Some(laravel::now()),
            check_failures: 0,
        })
        .await?;

        server::public_ip::ensure_stored(&mut server).await;

        let connected = match probe.agent_version {
            Some(_) => {
                output.push_str("==> Waiting for the agent to connect...\n");
                save_output(setup, &output).await?;
                agent::wait_until_connected(server.id, AGENT_CONNECT_WAIT).await
            }
            None => false,
        };
        let agent_note = agent_note(probe.agent_version.as_deref(), connected);

        // The agent may have connected since `server` was loaded, which changes the transport.
        let mut server = Server::query().find_or_fail(server.id).await?;
        ensure_swarm(&server, setup, &mut output).await?;
        let proxy_note = if ensure_traefik(&mut server, setup, &mut output).await? {
            "Traefik running"
        } else {
            "Traefik not running"
        };

        AuditRecorded::on(&user, "server.setup", &server).detail(&docker).await;

        let message = format!("Server setup complete ({docker}, {agent_note}, {proxy_note}).");
        finish(setup, ServerSetupStatus::Succeeded, &message).await
    }
}

/// Setup output as whole lines: chunks end anywhere, so writing them as they come would let stderr
/// cut a stdout line in two.
#[derive(Default)]
pub struct SetupOutput {
    pub text: String,
    stdout: LineSplitter,
    stderr: LineSplitter,
}

impl SetupOutput {
    pub fn push(&mut self, event: ExecStreamEvent) {
        let lines = match event {
            ExecStreamEvent::Stdout(bytes) => self.stdout.push(&bytes),
            ExecStreamEvent::Stderr(bytes) => self.stderr.push(&bytes),
        };
        for line in lines {
            if self.text.len() < MAX_CAPTURED_BYTES {
                self.text.push_str(&line);
                self.text.push('\n');
            }
        }
    }

    /// The whole output, including lines that never got their newline.
    pub fn finish(mut self) -> String {
        for line in self.stdout.finish().into_iter().chain(self.stderr.finish()) {
            self.text.push_str(&line);
            self.text.push('\n');
        }
        self.text
    }
}

/// The host part of the completion message; `None` means the install or update did not happen.
pub fn agent_note(installed: Option<&str>, connected: bool) -> String {
    match installed {
        None => "host agent not installed or updated, see the log".to_string(),
        Some(version) if connected => format!("agent {version} connected"),
        Some(version) => format!("agent {version} installed, not connected yet"),
    }
}

/// Starts a one-node Swarm and the shared overlay network on the panel's own host. Remote servers stay
/// standalone Docker hosts so they can be initialized or joined to a cluster in one click later.
/// Failure is only a warning: a standalone Docker host deploys everything except Swarm stacks.
pub async fn ensure_swarm(server: &Server, setup: &mut ServerSetup, output: &mut String) -> laravel::Result<()> {
    if server.is_local != Some(true) {
        output.push_str(
            "==> Swarm left off: this is a standalone Docker host. Init or join a Swarm from the Swarm page.\n",
        );
        save_output(setup, output).await?;
        return Ok(());
    }
    output.push_str("==> Checking Docker Swarm...\n");
    let outcome = tokio::time::timeout(SWARM_WAIT, swarm::ensure_cluster(server))
        .await
        .unwrap_or_else(|_| Err("Timed out.".to_string()));
    match outcome {
        Ok(note) => output.push_str(&format!("==> {note}.\n")),
        Err(error) => output.push_str(&format!(
            "==> Warning: Swarm setup failed: {error}\n==> The server stays a standalone Docker host; open its Swarm panel to retry.\n"
        )),
    }
    save_output(setup, output).await?;

    Ok(())
}

/// A proxy failure (such as ports 80/443 being taken) is only a warning: the server stays usable.
pub async fn ensure_traefik(
    server: &mut Server,
    setup: &mut ServerSetup,
    output: &mut String,
) -> laravel::Result<bool> {
    output.push_str("==> Setting up Traefik...\n");
    save_output(setup, output).await?;

    let outcome = tokio::time::timeout(TRAEFIK_WAIT, proxy::ensure(server))
        .await
        .unwrap_or_else(|_| Err("Timed out.".to_string()));
    let (status, line) = match &outcome {
        Ok(true) => (ProxyStatus::Running, "==> Traefik started.".to_string()),
        Ok(false) => (
            ProxyStatus::Running,
            "==> Traefik is already running; left unchanged.".to_string(),
        ),
        Err(error) => (
            ProxyStatus::Error,
            format!(
                "==> Warning: Traefik setup failed: {error}\n==> Check that ports 80 and 443 are free, then apply the proxy from Infra."
            ),
        ),
    };
    output.push_str(&line);
    output.push('\n');
    save_output(setup, output).await?;
    update!(server {
        proxy_status: status,
        proxy_last_checked_at: Some(laravel::now()),
    })
    .await?;

    Ok(outcome.is_ok())
}

/// Saves the setup's output, on its server when that can keep it, and records where.
pub async fn save_output(setup: &mut ServerSetup, output: &str) -> laravel::Result<()> {
    let server = match setup.log_path {
        Some(_) => None,
        None => Server::find(setup.server_id).await?,
    };
    let current = setup.log_path.as_deref();
    let path = log_files::save(server.as_ref(), LogKind::ServerSetup, setup.id, current, output).await?;
    if current != Some(path.as_str()) {
        update!(setup {
            log_path: Some(path.as_str()),
        })
        .await?;
    }
    Ok(())
}

async fn finish(setup: &mut ServerSetup, status: ServerSetupStatus, message: &str) -> laravel::Result<()> {
    update!(setup {
        status: status,
        message: Some(message),
        finished_at: Some(laravel::now()),
    })
    .await?;
    log_watch::touch(&LogKind::ServerSetup.path(setup.id)).await;

    Ok(())
}
