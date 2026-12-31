//! The `iroh` link to `openoxide-host`: the host dials the panel, then the panel opens the calls
//! on that connection.
//!
//! The `agent_commands` table stays the mailbox between processes: jobs, the scheduler and
//! queue workers insert rows; whichever web process owns the live link dispatches them. Link
//! health feeds the same `servers` columns the SSH fallback consults (`agent::is_live`), so a
//! dead `host_runner` silently routes deploys, proxy work and terminals back over SSH (`ServerExecutor`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use agent_proto::message::Capability;
use agent_proto::rpc::{
    AttachExecRequest, ExecTaskOutput, ExecTaskOutputKind, ExecTaskRequest, RunScriptRequest, RunTaskRequest,
    ServerMetricPoint, StreamStatsRequest,
};
use agent_proto::transport::{HostSession, LinkPath, Network, PanelListener, RelayChoice, TransportError};
use agent_proto::{AgentClient, Code, EndpointId, Status, Streaming};
use iroh::defaults::DEFAULT_RELAY_QUIC_PORT;
use iroh::endpoint::IncomingAddr;
use laravel::context::Context;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{MissedTickBehavior, interval, timeout};

use super::commands::CommandKind;
use super::identity;
use super::registry::{AgentRegistry, Link};
use super::session::{Connection, Session, cancel_on_host};
use super::types::{ContainerStat, Metrics, compose_project, parse_size};
use crate::config::agent::Agent;
use crate::config::timeouts::Timeouts;
use crate::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server};
use crate::services::server;
use crate::services::server::executor::{SCRIPTS_UNSUPPORTED, TASKS_UNSUPPORTED, is_link_error};
use wasm_monitor::docker_stats::ContainerHealth;

/// `servers.agent_protocol` of a server whose host links over `iroh`.
pub const AGENT_PROTOCOL: &str = "iroh";

const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);
const METRICS_EVERY: Duration = Duration::from_secs(15);
const OUTPUT_FLUSH_EVERY: Duration = Duration::from_millis(250);
const OUTPUT_FLUSH_BYTES: usize = 4096;
const RPC_TIMEOUT: Duration = Duration::from_secs(20);
/// How often the metrics stream asks Reverb whether anyone is still watching.
const VIEWER_CHECK_EVERY: Duration = Duration::from_secs(3);
/// The host sends a point every second; a stream this quiet is closed and reopened.
const METRICS_QUIET_LIMIT: Duration = Duration::from_secs(10);
const METRICS_RETRY_PAUSE: Duration = Duration::from_secs(5);
/// Connections that may be in their handshake at once; the rest wait in the endpoint's queue.
pub const MAX_PENDING_HANDSHAKES: usize = 64;
/// How often a session checks that its server still exists and keeps the same credential.
const CREDENTIAL_CHECK_EVERY: Duration = Duration::from_secs(5);

// ---- connecting ------------------------------------------------------------------------------

static LISTENER: OnceLock<PanelListener> = OnceLock::new();
static STARTING: AtomicBool = AtomicBool::new(false);

/// Server-process tick: starts the listener once, then keeps the panel's relay address known to the
/// processes that install hosts.
pub async fn maintain() -> laravel::Result<()> {
    if let Some(listener) = LISTENER.get() {
        identity::remember_relay(listener).await?;
        return Ok(());
    }
    let section = laravel::config().section::<Agent>().clone();
    let Some(bind) = section.listen_bind() else {
        return Ok(());
    };
    if STARTING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    match listen(bind, &section.iroh_relay).await {
        Ok(listener) => {
            tracing::info!(address = %bind, id = %listener.endpoint().id().fmt_short(), "Agent listener ready");
            let context = Context::current().expect("ticks run inside the application");
            tokio::spawn(context.scope(serve(listener.clone())));
            let _ = LISTENER.set(listener);
        }
        Err(error) => {
            STARTING.store(false, Ordering::SeqCst);
            tracing::error!(%error, address = %bind, "Could not start the agent listener");
        }
    }
    Ok(())
}

async fn listen(bind: &str, relay: &str) -> Result<PanelListener, String> {
    let network = Network {
        relay: RelayChoice::parse(relay).map_err(|error| error.to_string())?,
        bind: Some(
            bind.parse()
                .map_err(|_| format!("OPENOXIDE_IROH_BIND `{bind}` is not ip:port"))?,
        ),
    };
    PanelListener::bind(identity::key()?, &network)
        .await
        .map_err(|error| error.to_string())
}

/// Accepts dialing hosts until the listener closes. Each link runs in its own task.
pub async fn serve(listener: PanelListener) {
    let handshakes = Arc::new(Semaphore::new(MAX_PENDING_HANDSHAKES));
    loop {
        let permit = handshakes.clone().acquire_owned().await.expect("never closed");
        let Some(incoming) = listener.accept().await else {
            return;
        };
        let context = Context::current().expect("listener runs inside the application");
        tokio::spawn(context.scope(accept(incoming, permit)));
    }
}

/// A late reply from a relay's address discovery reaches the accept side as a new connection,
/// which can never authenticate.
pub fn is_relay_probe(from: &IncomingAddr) -> bool {
    matches!(from, IncomingAddr::Ip(address) if address.port() == DEFAULT_RELAY_QUIC_PORT)
}

async fn accept(incoming: iroh::endpoint::Incoming, permit: OwnedSemaphorePermit) {
    // A failed handshake proves no identity, so the address is all there is to find the dialer by.
    let from = incoming.remote_addr();
    match PanelListener::handshake(incoming, server_for).await {
        Ok((session, server)) => {
            drop(permit);
            run_session(server, session).await;
        }
        Err(TransportError::Unauthorized(id)) => {
            tracing::warn!(endpoint = %id, "Refused a host that no server is paired with");
        }
        Err(error) if is_relay_probe(&from) => tracing::debug!(%error, ?from, "Ignored a relay probe reply"),
        Err(error) => tracing::warn!(%error, ?from, "Agent handshake failed"),
    }
}

/// The server paired with the key the TLS handshake proved.
async fn server_for(id: EndpointId) -> Option<Server> {
    Server::query()
        .filter(Server::agent_endpoint_id.eq(id.to_string()))
        .first()
        .await
        .inspect_err(|error| tracing::warn!(%error, "Could not look up the dialing host"))
        .ok()
        .flatten()
}

// ---- the session -----------------------------------------------------------------------------

enum Event {
    /// Command id, text and the host's frame number (0 when it numbers none).
    Output(u64, String, u64),
    Done(u64, i32, Option<String>),
    /// The stream of a detached command broke; the command itself is still running.
    Broken(u64),
    Beat,
    Metrics(Result<Metrics, String>),
    Stats(Vec<ContainerStat>),
    Lost(String),
}

/// Runs one link until it drops, a newer link replaces it, or pings fail.
pub async fn run_session(server: Server, link: HostSession) {
    let Ok(registry) = laravel::resolve::<AgentRegistry>().await else {
        return;
    };
    let client = link.client();
    let hello = client.hello().clone();

    // Taken before the server row is updated; a revocation during the handshake differs from it.
    let credential = super::credential(&server);
    let (replaced_tx, mut replaced) = oneshot::channel();
    let transition = registry.transition(server.id).await;
    let link_id = registry.register(
        server.id,
        Link {
            client: client.clone(),
            replaced: replaced_tx,
        },
    );

    registry.record_updatable(server.id, client.has(Capability::ApplyUpdate));
    let connection = Connection {
        version: hello.agent_version,
        arch: hello.arch,
        instance_id: hello.instance_id,
        link: link_id,
        keeps_history: client.has(Capability::MetricsHistory),
        detaches: client.has(Capability::DetachedExec),
    };
    let mut session = Session::new(server, connection, registry.clone());
    if let Err(error) = session.mark_connected().await {
        tracing::warn!(%error, "Could not record host_runner connection");
    }
    drop(transition);

    let (events_tx, mut events) = mpsc::channel::<Event>(64);
    let heartbeat = spawn_heartbeat(session.server_id(), link, events_tx.clone());
    // Their own tasks: a half-polled future here could hold a database connection that another
    // branch of the session loop is waiting for.
    let live_containers = Context::current()
        .map(|context| tokio::spawn(context.scope(server::containers::publish(session.server().clone()))));

    // While someone watches, the host streams a point every second and the poll below only
    // feeds the container count.
    let streaming = Arc::new(AtomicBool::new(false));
    let live_metrics = Context::current().map(|context| {
        let task = follow_metrics(
            client.clone(),
            session.server_id(),
            streaming.clone(),
            events_tx.clone(),
        );
        tokio::spawn(context.scope(task))
    });

    let (mut metrics_busy, mut metrics_due) = (false, Instant::now() - METRICS_EVERY);
    let mut running_containers = 0u32;
    let mut tick = interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut output_tick = interval(OUTPUT_FLUSH_EVERY);
    output_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

    let mut credential_checked: Option<Instant> = None;

    let mut revoked = false;
    loop {
        tokio::select! {
            Some(event) = events.recv() => match event {
                Event::Output(id, text, seq) => {
                    if session.record_output(id, &text, seq) >= OUTPUT_FLUSH_BYTES {
                        session.flush_output().await;
                    }
                }
                Event::Broken(id) => {
                    session.flush_output().await;
                    session.release(id).await;
                }
                Event::Done(id, exit, error) => session.finish_command(id, exit, error).await,
                Event::Beat => {
                    session.touch_heartbeat().await;
                    session.renew_leases().await;
                }
                Event::Metrics(result) => {
                    metrics_busy = false;
                    match result {
                        Ok(mut metrics) => {
                            // Older hosts do not count containers; the usage samples do.
                            if metrics.containers_running == 0 {
                                metrics.containers_running = running_containers;
                            }
                            session.heartbeat(metrics).await;
                        }
                        Err(error) => tracing::warn!(server_id = session.server_id(), %error, "Could not collect host metrics"),
                    }
                }
                Event::Stats(containers) => {
                    running_containers = u32::try_from(containers.len()).unwrap_or(u32::MAX);
                    session.record_service_stats(&containers).await;
                    session.record_container_history(&containers).await;
                }
                Event::Lost(reason) => {
                    tracing::info!(server = session.server_id(), %reason, "host_runner link lost");
                    break;
                }
            },
            _ = &mut replaced => break,
            _ = output_tick.tick() => session.flush_output().await,
            _ = tick.tick() => {
                // Another process (`agent:token`) revokes without reaching this registry.
                if credential_checked.is_none_or(|at| at.elapsed() >= CREDENTIAL_CHECK_EVERY) {
                    credential_checked = Some(Instant::now());
                    if session.is_revoked(&credential).await {
                        registry.disconnect(session.server_id());
                        revoked = true;
                        break;
                    }
                }
                if !metrics_busy && metrics_due.elapsed() >= METRICS_EVERY {
                    metrics_due = Instant::now();
                    metrics_busy = !streaming.load(Ordering::Relaxed);
                    spawn_collectors(client.clone(), events_tx.clone(), metrics_busy);
                }
                session.stop_cancelled(&client).await;
                adopt_detached(&mut session, &client, &events_tx).await;
                dispatch_pending(&mut session, &client, &events_tx).await;
            }
        }
    }
    heartbeat.abort();
    if let Some(sampler) = live_containers {
        sampler.abort();
    }
    if let Some(stream) = live_metrics {
        stream.abort();
    }
    let revoked = revoked || session.is_revoked(&credential).await;
    session.finish(revoked).await;
}

/// Logs when the link starts or changes between a direct path and a relay.
fn log_path(server: u64, connection: &iroh::endpoint::Connection, last: &mut Option<LinkPath>) {
    let Some((path, rtt)) = LinkPath::selected(connection) else {
        return;
    };
    if last.as_ref() != Some(&path) {
        tracing::info!(server, rtt_ms = rtt.as_millis() as u64, "host_runner link is {path}");
        *last = Some(path);
    }
}

/// Pings the host, and reports the link lost as soon as either the ping or the connection fails.
fn spawn_heartbeat(server: u64, mut link: HostSession, events: mpsc::Sender<Event>) -> AbortHandle {
    tokio::spawn(async move {
        let connection = link.connection().clone();
        let mut path = None;
        let reason = loop {
            if let Err(error) = link.ping().await {
                break error.to_string();
            }
            log_path(server, &connection, &mut path);
            if events.send(Event::Beat).await.is_err() {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(HEARTBEAT_EVERY) => {}
                reason = connection.closed() => break reason.to_string(),
            }
        };
        let _ = events.send(Event::Lost(reason)).await;
    })
    .abort_handle()
}

/// Host metrics and per-container usage, collected off the session loop so a slow Docker
/// never delays command dispatch.
fn spawn_collectors(client: AgentClient, events: mpsc::Sender<Event>, with_metrics: bool) {
    if with_metrics {
        let metrics_client = client.clone();
        let metrics_events = events.clone();
        tokio::spawn(async move {
            let call = metrics_client.get_server_metrics();
            let result = match timeout(RPC_TIMEOUT, call).await {
                Ok(Ok(response)) => response
                    .metrics
                    .last()
                    .map(metrics_from_point)
                    .ok_or_else(|| "GetServerMetrics returned no samples".into()),
                Ok(Err(error)) => Err(format!("GetServerMetrics: {error}")),
                Err(_) => Err("GetServerMetrics timed out".into()),
            };
            let _ = metrics_events.send(Event::Metrics(result)).await;
        });
    }
    tokio::spawn(async move {
        if let Some(containers) = collect_stats(client).await {
            let _ = events.send(Event::Stats(containers)).await;
        }
    });
}

/// Opens `StreamServerMetrics` while a page is subscribed to the server's channel and forwards
/// each point to the session. `streaming` tells the session the background poll can rest.
async fn follow_metrics(client: AgentClient, server_id: u64, streaming: Arc<AtomicBool>, events: mpsc::Sender<Event>) {
    loop {
        if !server::containers::has_viewers(server_id).await {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        streaming.store(true, Ordering::Relaxed);
        let ended = stream_metrics(&client, server_id, &events).await;
        streaming.store(false, Ordering::Relaxed);
        if let Err(error) = ended {
            tracing::debug!(server_id, %error, "Metrics stream stopped");
            tokio::time::sleep(METRICS_RETRY_PAUSE).await;
        }
    }
}

/// `Ok` once the last viewer leaves; dropping the stream tells the host to stop sampling.
async fn stream_metrics(client: &AgentClient, server_id: u64, events: &mpsc::Sender<Event>) -> Result<(), String> {
    let response = client.stream_server_metrics().await;
    let mut points = response.map_err(|status| status.message().to_string())?;
    let mut check = interval(VIEWER_CHECK_EVERY);
    check.set_missed_tick_behavior(MissedTickBehavior::Delay);
    check.tick().await;
    loop {
        tokio::select! {
            point = timeout(METRICS_QUIET_LIMIT, points.message()) => {
                let point = point
                    .map_err(|_| "the host stopped sending metrics".to_string())?
                    .map_err(|status| status.message().to_string())?
                    .ok_or("the host closed the metrics stream")?;
                if events.send(Event::Metrics(Ok(metrics_from_point(&point)))).await.is_err() {
                    return Ok(());
                }
            }
            _ = check.tick() => if !server::containers::has_viewers(server_id).await {
                return Ok(());
            },
        }
    }
}

/// One usage sample of every running container, read from the Docker socket by the host.
pub async fn collect_stats(client: AgentClient) -> Option<Vec<ContainerStat>> {
    let collect = async {
        let request = StreamStatsRequest {
            stream: false,
            ..Default::default()
        };
        let mut stream = client.stream_container_stats(request).await.ok()?;
        let mut containers = Vec::new();
        while let Some(frame) = stream.message().await.ok()? {
            containers.extend(parse_stats_line(&frame.json_line));
        }
        Some(containers)
    };
    timeout(Duration::from_secs(30), collect).await.ok()?
}

fn metrics_from_point(p: &ServerMetricPoint) -> Metrics {
    let gb = |v: f64| (v * 1e9) as u64;
    Metrics {
        cpu_percent: p.cpu,
        mem_used: gb(p.mem_used_gb),
        mem_total: gb(p.mem_total_gb),
        disk_used: gb(p.disk_used_gb),
        disk_total: gb(p.disk_total_gb),
        load1: p.load1,
        uptime_seconds: p.uptime,
        net_rx: p.network_in as u64,
        net_tx: p.network_out as u64,
        containers_running: p.containers_running.unwrap_or(0),
    }
}

/// Parses one `docker stats --format {{json .}}` line.
pub fn parse_stats_line(line: &str) -> Option<ContainerStat> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let name = v["Name"].as_str()?.to_string();
    let cpu = v["CPUPerc"]
        .as_str()?
        .trim()
        .trim_end_matches('%')
        .parse::<f64>()
        .ok()?;
    let (used, limit) = v["MemUsage"].as_str()?.split_once('/')?;
    let compose_project = compose_project(&name).map(str::to_string);
    let (net_rx, net_tx) = byte_pair(&v["NetIO"]);
    let (block_read, block_write) = byte_pair(&v["BlockIO"]);
    Some(ContainerStat {
        name,
        compose_project,
        cpu_percent: cpu.max(0.0),
        mem_used: parse_size(used)?,
        mem_limit: parse_size(limit)?,
        net_rx,
        net_tx,
        block_read,
        block_write,
        health: v["Health"].as_str().and_then(ContainerHealth::parse),
        restart_count: v["RestartCount"].as_u64(),
    })
}

/// A `12kB / 3MB` column; 0 for what is missing or unreadable.
fn byte_pair(value: &serde_json::Value) -> (u64, u64) {
    let (first, second) = value.as_str().and_then(|v| v.split_once('/')).unwrap_or_default();
    (parse_size(first).unwrap_or(0), parse_size(second).unwrap_or(0))
}

// ---- mailbox dispatch ------------------------------------------------------------------------

async fn dispatch_pending(session: &mut Session, client: &AgentClient, events: &mpsc::Sender<Event>) {
    let pending = AgentCommand::query()
        .filter(AgentCommand::server_id.eq(session.server_id()))
        .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
        .order_by(AgentCommand::id.asc())
        .limit(10)
        .get()
        .await
        .unwrap_or_default();

    for command in pending {
        let id = command.id;
        if !session.claim(id).await {
            continue;
        }
        match start_command(&command, client, events, session.detaches()) {
            Ok(task) => {
                tracing::debug!(id, "dispatched agent command to the host");
                session.track(id, task, host_command_id(&command));
            }
            Err(error) => session.finish_command(id, 1, Some(error)).await,
        }
    }
}

/// Rejoins the commands an earlier link left running on this host.
async fn adopt_detached(session: &mut Session, client: &AgentClient, events: &mpsc::Sender<Event>) {
    if !session.detaches() {
        return;
    }
    let detached = match session.detached_commands().await {
        Ok(detached) => detached,
        Err(error) => {
            tracing::warn!(server_id = session.server_id(), %error, "Could not read detached commands");
            return;
        }
    };
    for command in detached {
        let id = command.id;
        let command_id = host_command_id(&command);
        let Some(after_seq) = session.adopt(&command).await else {
            continue;
        };
        if command.status == AgentCommandStatus::Cancelling {
            cancel_on_host(client.clone(), command_id);
            session.finish_command(id, 130, Some("Cancelled.".to_string())).await;
            continue;
        }
        let (client, events) = (client.clone(), events.clone());
        let request = AttachExecRequest {
            command_id: command_id.clone(),
            after_seq,
        };
        let task = tokio::spawn(async move {
            let done = match client.attach_exec(request).await {
                Ok(stream) => relay(stream, id, true, &events).await,
                Err(status) if is_link_error(&status) => Event::Broken(id),
                Err(status) => Event::Done(id, 1, Some(format!("Agent disconnected: {}", status.message()))),
            };
            let _ = events.send(done).await;
        });
        session.track(id, task.abort_handle(), command_id);
    }
}

/// What the host knows a command by: unique across database resets, so the host can refuse a second
/// delivery.
fn host_command_id(command: &AgentCommand) -> String {
    format!("{}:{}", command.id, command.created_at)
}

fn start_command(
    command: &AgentCommand,
    client: &AgentClient,
    events: &mpsc::Sender<Event>,
    detach: bool,
) -> Result<AbortHandle, String> {
    let id = command.id;
    let (client, events) = (client.clone(), events.clone());
    let kind: CommandKind =
        serde_json::from_str(&command.payload).map_err(|e| format!("Invalid command payload: {e}"))?;
    let command_id = host_command_id(command);
    let timeout_seconds = laravel::config().section::<Timeouts>().deploy_command_secs();
    let task = if let CommandKind::Script { script, stdin } = kind {
        let request = RunScriptRequest {
            script,
            stdin: stdin.unwrap_or_default().into_bytes(),
            timeout_seconds,
            command_id,
            detach,
        };
        tokio::spawn(async move {
            let done = match client.run_script(request).await {
                Ok(stream) => relay(stream, id, detach, &events).await,
                Err(status) if status.code() == Code::Unimplemented => {
                    Event::Done(id, 1, Some(SCRIPTS_UNSUPPORTED.to_string()))
                }
                Err(status) => failed_to_start(id, detach, &status),
            };
            let _ = events.send(done).await;
        })
    } else if let CommandKind::Task { task } = kind {
        let request = RunTaskRequest {
            stdin: task.into_bytes(),
            timeout_seconds,
            command_id,
            detach,
        };
        tokio::spawn(async move {
            let done = match client.run_task(request).await {
                Ok(stream) => relay(stream, id, detach, &events).await,
                Err(status) if status.code() == Code::Unimplemented => {
                    Event::Done(id, 1, Some(TASKS_UNSUPPORTED.to_string()))
                }
                Err(status) => failed_to_start(id, detach, &status),
            };
            let _ = events.send(done).await;
        })
    } else {
        let (program, args, stdin) = kind.invocation();
        let request = ExecTaskRequest {
            command: shell_join(&program, &args),
            stdin: stdin.unwrap_or_default().into_bytes(),
            timeout_seconds,
            command_id,
            detach,
            ..Default::default()
        };
        tokio::spawn(async move {
            let done = match client.exec_task(request).await {
                Ok(stream) => relay(stream, id, detach, &events).await,
                Err(status) => failed_to_start(id, detach, &status),
            };
            let _ = events.send(done).await;
        })
    };
    Ok(task.abort_handle())
}

/// A call lost with the link may still have reached the host, so a detached one is rejoined.
fn failed_to_start(id: u64, detach: bool, status: &Status) -> Event {
    if detach && is_link_error(status) {
        Event::Broken(id)
    } else {
        Event::Done(id, 1, Some(status.message().to_string()))
    }
}

/// Forwards a command's frames to the session until it ends or its stream breaks.
async fn relay(mut stream: Streaming<ExecTaskOutput>, id: u64, detach: bool, events: &mpsc::Sender<Event>) -> Event {
    let broken = |reason: &str| match detach {
        true => Event::Broken(id),
        false => Event::Done(id, 1, Some(reason.to_string())),
    };
    loop {
        match stream.message().await {
            Ok(Some(frame)) => match frame.kind {
                ExecTaskOutputKind::Stdout | ExecTaskOutputKind::Stderr => {
                    let text = String::from_utf8_lossy(&frame.data).into_owned();
                    let _ = events.send(Event::Output(id, text, frame.seq)).await;
                }
                ExecTaskOutputKind::Exit => return Event::Done(id, frame.exit_code, None),
                ExecTaskOutputKind::Error => return Event::Done(id, 1, Some(frame.error)),
                ExecTaskOutputKind::Unspecified => {}
            },
            Ok(None) => return broken("host_runner closed the stream early"),
            Err(status) if is_link_error(&status) => return broken(status.message()),
            Err(status) => return Event::Done(id, 1, Some(status.message().to_string())),
        }
    }
}

/// Quotes each word so `host_runner`'s shell-free word splitter reproduces the argv exactly.
pub fn shell_join(program: &str, args: &[String]) -> String {
    let quote = |word: &str| format!("'{}'", word.replace('\'', "'\\''"));
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .map(quote)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a server counts as linked right now (for UI and tests).
pub fn is_linked(server: &Server) -> bool {
    server.agent_protocol == AGENT_PROTOCOL && server.agent_status == AgentStatus::Connected
}

#[cfg(test)]
#[path = "link_test.rs"]
mod tests;
