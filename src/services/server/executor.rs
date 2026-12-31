//! The one place that decides how the panel talks to a server.
//!
//! A live `openoxide-host` carries every operation unless the server is pinned to SSH; any
//! other state falls back to SSH (`oxos` + `russh`) unless the server is pinned to the agent.
//! Deployments, the proxy and the browser terminal all go through [`ServerExecutor`].

use std::sync::Arc;
use std::time::Duration;

use agent_proto::message::{Capability, StreamKind};
use agent_proto::rpc::{
    AttachExecRequest, CancelExecRequest, ExecTaskOutput, ExecTaskOutputKind, ExecTaskRequest, FileUploadHeader,
    RunScriptRequest, RunTaskRequest, ShellMessage, ShellOpen, TerminalEnv,
};
use agent_proto::transport::LinkPath;
use agent_proto::{AgentClient, Code, Status, Streaming};
use async_trait::async_trait;
use laravel::context::Context;
use laravel::model::{create, update};
use os::docker::handles::containers::{ExecEvent, ExecInput};
use os::docker::{DockerApi, DockerCli, DockerSocket};
use os::env::locale::DEFAULT_LOCALE;
use os::env::terminal::ColorVar;
use os::exec::{
    AgentCommandRequest, AgentExecutor, AgentTransport, CommandEnd, CommandExecutor, CommandFinished, CommandObserver,
    ExecError, ExecResult, ExecStreamEvent, capture,
};
use os::ssh::{RusshSession, RusshTerminal, execute_russh_cmd_stream};
use platform::utils::setup::HostTool;
use tokio::sync::{Mutex, OnceCell, mpsc};

use crate::config::timeouts::Timeouts;
use crate::models::{AgentCommand, AgentCommandStatus, Server, ServerTransport, SshKey};
use crate::services::agent::commands::CommandKind;
use crate::services::agent::session::{MAX_OUTPUT_BYTES, split_truncated};
use crate::services::agent::{self, AgentRegistry, link::shell_join};
use crate::services::server::host_trace::{self, HostRef, Op, Outcome, Reason, Trace, Transport};
use crate::services::{log_files, server, ssh, ssh_agent};

const POLL_EVERY: Duration = Duration::from_millis(200);
/// How long a queued command may wait for an agent that is not connected before it is given up on,
/// so a host that dies mid-deployment fails the deployment instead of holding it for the full timeout.
const OFFLINE_GRACE: Duration = Duration::from_secs(30);
/// How long a command stays attachable while its host is away.
pub const REATTACH_GRACE: Duration = Duration::from_secs(600);
const REATTACH_EVERY: Duration = Duration::from_millis(300);
/// The longest a host lets one command run, after which there is nothing left to cancel.
const CANCEL_WINDOW: Duration = Duration::from_secs(3600);
/// What a command fails with on a host that predates `RunScript`.
pub const SCRIPTS_UNSUPPORTED: &str = "This agent cannot run scripts; update it.";
/// What a task fails with on a host that predates `RunTask`.
pub const TASKS_UNSUPPORTED: &str = "This agent cannot run tasks; update it.";
const DOCKER_SOCKET: &str = "/var/run/docker.sock";
const NO_KEY: &str = "Agent is offline and the server has no SSH key attached for fallback.";

fn deploy_command_secs() -> u32 {
    laravel::config().section::<Timeouts>().deploy_command_secs()
}

/// How a task may reach a host this process holds no link to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Stored in the mailbox for the process that holds the link.
    LinkOrMailbox,
    /// Not at all, as the task holds secrets.
    LinkOnly,
}

/// Which transport an operation uses for a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Agent,
    Ssh,
}

/// The live host wins unless the server is pinned to SSH; any other state falls back to SSH.
pub fn route_for(transport: ServerTransport, agent_live: bool) -> Result<Route, String> {
    match (transport, agent_live) {
        (ServerTransport::Ssh, _) => Ok(Route::Ssh),
        (_, true) => Ok(Route::Agent),
        (ServerTransport::Agent, false) => Err("Agent is not connected.".to_string()),
        (ServerTransport::Auto, false) => Ok(Route::Ssh),
    }
}

pub fn route(server: &Server) -> Result<Route, String> {
    route_for(server.transport, agent::is_live(server))
}

#[derive(Debug)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    /// Stdout on success, otherwise the failure detail the caller can show.
    pub fn into_success(self) -> Result<String, String> {
        if self.code == 0 {
            return Ok(String::from_utf8_lossy(&self.stdout).into_owned());
        }
        let stderr = String::from_utf8_lossy(&self.stderr);
        let detail = stderr.trim();
        let detail = if detail.is_empty() {
            String::from_utf8_lossy(&self.stdout).trim().to_string()
        } else {
            detail.to_string()
        };
        Err(format!("Command exited with {}: {detail}", self.code))
    }
}

#[derive(Clone)]
pub struct ServerExecutor {
    server: Server,
    route: Route,
    session: Arc<OnceCell<RusshSession>>,
}

impl std::fmt::Debug for ServerExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerExecutor")
            .field("server_id", &self.server.id)
            .field("route", &self.route)
            .finish_non_exhaustive()
    }
}

impl ServerExecutor {
    pub fn new(server: &Server) -> Result<Self, String> {
        Ok(Self {
            server: server.clone(),
            route: route(server)?,
            session: Arc::default(),
        })
    }

    pub fn route(&self) -> Route {
        self.route
    }

    pub(crate) fn host_ref(&self) -> HostRef {
        HostRef {
            server_id: self.server.id,
        }
    }

    pub(crate) async fn link_path(&self) -> Option<(LinkPath, Duration)> {
        self.agent_client().await?.path()
    }

    /// Why work for this server is not handed to its host as one task.
    pub(crate) async fn why_not_task(&self) -> Reason {
        match self.route {
            Route::Agent if self.agent_client().await.is_none() => Reason::NoLinkHere,
            _ => self.ssh_reason(),
        }
    }

    /// Why a command goes over SSH. On the agent route, only a host that cannot run it sends one here.
    fn ssh_reason(&self) -> Reason {
        match (self.server.transport, self.route) {
            (ServerTransport::Ssh, _) => Reason::PinnedSsh,
            (_, Route::Ssh) => Reason::AgentOffline,
            (_, Route::Agent) => Reason::HostTooOld,
        }
    }

    async fn wire_call(&self, transport: Transport, kind: StreamKind) -> Trace {
        let mut trace = Trace::wire(transport, Op::Call(kind), self.host_ref()).await;
        match transport {
            Transport::AgentRpc | Transport::AgentTask => trace.set_path(self.link_path().await),
            Transport::Mailbox => trace.set_reason(Reason::NoLinkHere),
            Transport::SshFallback => trace.set_reason(self.ssh_reason()),
        }
        trace
    }

    /// Runs one allow-listed program and buffers its output. A non-zero exit is reported in
    /// `Output::code`; `Err` means the transport itself failed.
    pub async fn exec(&self, program: &str, args: &[&str], stdin: &[u8], timeout: Duration) -> Result<Output, String> {
        let (tx, mut rx) = mpsc::channel(64);
        let run = self.exec_stream(program, args, stdin, timeout, tx);
        let collect = async {
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            while let Some(event) = rx.recv().await {
                match event {
                    ExecStreamEvent::Stdout(bytes) => capture(&mut stdout, &bytes),
                    ExecStreamEvent::Stderr(bytes) => capture(&mut stderr, &bytes),
                }
                .map_err(|error| error.to_string())?;
            }
            Ok::<_, String>((stdout, stderr))
        };
        tokio::pin!(run, collect);
        // An output over the cap drops `run`, which cancels the command on the host.
        let (code, (stdout, stderr)) = tokio::select! {
            code = &mut run => (code, collect.await?),
            output = &mut collect => {
                let output = output?;
                (run.await, output)
            }
        };
        Ok(Output {
            code: code?,
            stdout,
            stderr,
        })
    }

    /// Like [`exec`](Self::exec) but forwards output as it arrives; resolves to the exit code.
    pub async fn exec_stream(
        &self,
        program: &str,
        args: &[&str],
        stdin: &[u8],
        timeout: Duration,
        output: mpsc::Sender<ExecStreamEvent>,
    ) -> Result<i32, String> {
        let request = AgentCommandRequest {
            program: program.to_string(),
            args: args.iter().map(ToString::to_string).collect(),
            stdin: stdin.to_vec(),
            timeout_seconds: u32::try_from(timeout.as_secs().max(1)).unwrap_or(u32::MAX),
        };
        match self.route {
            Route::Agent => self.agent_exec(request, output).await.map_err(|e| e.to_string()),
            Route::Ssh => self.ssh_exec(request, output).await,
        }
    }

    /// Hands a `host_tasks` task to the agent once; its events arrive as stdout lines. A host that
    /// predates the call or the task answers [`TASKS_UNSUPPORTED`], having started nothing.
    pub async fn run_task(
        &self,
        task: String,
        command_id: String,
        timeout_seconds: u32,
        delivery: Delivery,
        output: mpsc::Sender<ExecStreamEvent>,
        trace: Option<&mut Trace>,
    ) -> ExecResult<i32> {
        match self.agent_client().await {
            Some(client) => {
                let request = RunTaskRequest {
                    stdin: task.into_bytes(),
                    timeout_seconds,
                    command_id,
                    detach: true,
                };
                run_over_link(self.server.id, client, Start::Task(request), output).await
            }
            // Answering this way says nothing was started, so the caller runs the task itself.
            None if delivery == Delivery::LinkOnly => Err(ExecError::Agent(TASKS_UNSUPPORTED.to_string())),
            None => {
                let kind = CommandKind::Task { task };
                exec_over_mailbox(self.server.id, kind, timeout_seconds, output, trace).await
            }
        }
    }

    /// Writes `bytes` to `destination` on the server (the host only accepts its upload roots).
    pub async fn upload(&self, destination: &str, bytes: Vec<u8>) -> Result<(), String> {
        if self.route == Route::Agent
            && let Some(client) = self.agent_client().await
        {
            let trace = self.wire_call(Transport::AgentRpc, StreamKind::UploadFile).await;
            let uploaded = upload_over_link(&client, destination, bytes).await;
            trace.finish(if uploaded.is_ok() { Outcome::Ok } else { Outcome::Err });
            return uploaded;
        }
        // No link in this process (queue worker) or SSH route: `tee` streams the bytes either way.
        let output = self
            .exec("tee", &[destination], &bytes, Duration::from_secs(120))
            .await?;
        output.into_success().map(drop)
    }

    /// Opens an interactive PTY on the host: the host's `Shell` stream when the link lives in this
    /// process, otherwise an SSH PTY.
    pub async fn shell(&self, cols: u16, rows: u16, shell: Option<&str>) -> Result<Shell, String> {
        self.shell_in(None, cols, rows, shell).await
    }

    /// Opens an interactive PTY inside `container`.
    pub async fn container_shell(
        &self,
        container: &str,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
    ) -> Result<Shell, String> {
        self.shell_in(Some(container), cols, rows, shell).await
    }

    async fn shell_in(
        &self,
        container: Option<&str>,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
    ) -> Result<Shell, String> {
        let shell = match shell {
            Some(name @ ("bash" | "sh" | "ash" | "zsh")) => Some(name),
            _ => None,
        };
        if self.route == Route::Agent
            && let Some(client) = self.agent_client().await
        {
            match open_agent_shell(client, container, cols, rows, shell).await {
                Ok(open) => return Ok(open),
                Err(error) if self.server.transport == ServerTransport::Agent => return Err(error),
                Err(error) => tracing::info!(server = self.server.id, %error, "Agent shell unavailable; using SSH"),
            }
        } else if self.server.transport == ServerTransport::Agent && self.route == Route::Agent {
            return Err("The host link is not held by this process; retry in a moment.".into());
        }

        let session = self.ssh_session().await?;
        if let Some(name) = container {
            // No CLI fallback: a `docker exec` terminal leaves its process running on disconnect.
            return self
                .open_ssh_container_shell(name, cols, rows, shell.unwrap_or("bash"))
                .await
                .map_err(|error| {
                    format!(
                        "Cannot open a container terminal through {DOCKER_SOCKET} over SSH: {error}. \
                         The SSH user needs access to that socket and sshd must allow stream-local forwarding."
                    )
                });
        }
        let terminal = RusshTerminal::connect(session, cols, rows, shell)
            .await
            .map_err(|e| format!("Failed to start PTY shell: {e}"))?;
        Ok(Shell {
            kind: ShellKind::Ssh {
                terminal,
                _session: self.session.clone(),
            },
        })
    }

    /// The Engine API socket of an SSH server, forwarded over one SSH connection.
    pub async fn docker_api_over_ssh(&self) -> Result<DockerApi, String> {
        self.ssh_session().await?;
        Ok(DockerApi::over(DockerSocket::Ssh {
            session: self.session.clone(),
            path: DOCKER_SOCKET.into(),
        }))
    }

    /// Engine API exec over the SSH connection. Cleanup signals run over SSH too.
    async fn open_ssh_container_shell(
        &self,
        container: &str,
        cols: u16,
        rows: u16,
        shell: &str,
    ) -> Result<Shell, String> {
        let socket = DockerSocket::Ssh {
            session: self.session.clone(),
            path: DOCKER_SOCKET.into(),
        };
        let cli = DockerCli::new_local();
        let containers = cli.containers();
        let open = containers
            .socket_stream(container)
            .socket(socket)
            .cmd([shell])
            .size(cols.clamp(10, 500), rows.clamp(5, 200))
            .default_utf8_locale()
            .connect();
        let exec = tokio::time::timeout(Duration::from_secs(10), open)
            .await
            .map_err(|_| "Docker did not start the shell in time".to_string())?
            .map_err(|e| e.to_string())?;

        let mut over_ssh = self.clone();
        over_ssh.route = Route::Ssh;
        let (input, requests) = mpsc::channel(64);
        let (events, output) = mpsc::channel(64);
        tokio::spawn(exec.bridge(requests, events, over_ssh.builders(Duration::from_secs(10))));
        Ok(Shell {
            kind: ShellKind::Exec {
                input,
                output: Mutex::new(output),
                exit: std::sync::Mutex::new(None),
            },
        })
    }

    /// An `os` command executor for deployments, backed by the same route.
    pub async fn command_executor(&self) -> Result<CommandExecutor, String> {
        match self.route {
            Route::Agent => Ok(self.transport_executor(deploy_command_secs())),
            Route::Ssh => self.ssh_command_executor().await,
        }
    }

    /// Runs typed `os` builders over the same transport as [`exec`](Self::exec). A non-zero exit
    /// is `ExecError::CommandFailed`.
    pub fn builders(&self, timeout: Duration) -> CommandExecutor {
        self.transport_executor(u32::try_from(timeout.as_secs().max(1)).unwrap_or(u32::MAX))
    }

    pub fn docker(&self, timeout: Duration) -> DockerCli {
        DockerCli::from_executor(self.builders(timeout))
    }

    /// Runs any program or `os` script: through the live agent's `RunScript`, or over SSH when the
    /// agent is away (or too old to know the call). A host that refuses shells is an error.
    pub async fn script_executor(&self) -> Result<CommandExecutor, String> {
        if self.route == Route::Ssh {
            return self.ssh_command_executor().await;
        }
        let executor = self.over_agent(deploy_command_secs(), true);
        // Only a host without the flag (too old, shells off, or linked elsewhere) is asked.
        if self
            .agent_client()
            .await
            .is_some_and(|client| client.has(Capability::Script))
        {
            return Ok(executor);
        }
        match executor.run("true", std::iter::empty::<&str>()).await {
            Ok(_) => Ok(executor),
            Err(error) if error.to_string().contains(SCRIPTS_UNSUPPORTED) => self.ssh_command_executor().await,
            Err(error) => Err(format!(
                "The agent did not run the command: {error}. \
                 Allow shells on the host (OPENOXIDE_ALLOW_SHELL=1) or set the server's transport to SSH."
            )),
        }
    }

    /// [`script_executor`](Self::script_executor) that never goes through the mailbox, for work
    /// whose bytes must arrive whole and stay out of the panel's logs.
    pub async fn direct_script_executor(&self) -> Result<CommandExecutor, String> {
        if self.route == Route::Agent && self.agent_client().await.is_none() {
            return Err("The agent link is not ready in this process. Try again in a moment.".into());
        }
        self.script_executor().await
    }

    fn transport_executor(&self, timeout_seconds: u32) -> CommandExecutor {
        self.over_agent(timeout_seconds, false)
    }

    fn over_agent(&self, timeout_seconds: u32, script: bool) -> CommandExecutor {
        let transport = Arc::new(PanelTransport {
            executor: self.clone(),
            context: Context::current().expect("server commands run inside the application"),
            timeout_seconds,
            script,
        });
        CommandExecutor::Agent(AgentExecutor::new(transport).with_timeout_seconds(timeout_seconds))
    }

    /// An `os` command executor over SSH, for work the agent host does not allow.
    pub async fn ssh_command_executor(&self) -> Result<CommandExecutor, String> {
        if self.server.transport == ServerTransport::Agent {
            return Err("This operation runs over SSH. Change the server's transport from agent-only.".into());
        }
        let (server, key) = self.ssh_credentials().await?;
        let timeout = Duration::from_secs(u64::from(deploy_command_secs()));
        Ok(match ssh::remote_executor_for(&server, &key).await? {
            CommandExecutor::Remote(remote) => {
                let remote = remote.with_command_timeout(timeout);
                CommandExecutor::Remote(Box::new(remote.with_observer(self.ssh_observer().await)))
            }
            other => other,
        })
    }

    /// Logs and counts the commands of an SSH executor, which do not pass through [`ssh_exec`](Self::ssh_exec).
    async fn ssh_observer(&self) -> CommandObserver {
        let (tally, host, reason) = (host_trace::tally().await, self.host_ref(), self.ssh_reason());
        CommandObserver::new(move |program| -> CommandFinished {
            let op = Op::Call(StreamKind::ExecTask);
            let mut trace = Trace::counted(tally.as_deref(), Transport::SshFallback, op, host);
            trace.set_program(program);
            trace.set_reason(reason);
            Box::new(move |end| match end {
                CommandEnd::Exited(code) => trace.exited(code.unwrap_or(-1)),
                CommandEnd::Failed => trace.finish(Outcome::Err),
            })
        })
    }

    /// One typed call answered by the host itself, without a shell. `None` when there is no link
    /// in this process or the host predates the call, so the caller takes its own fallback.
    pub async fn typed<T, F>(&self, kind: StreamKind, call: impl FnOnce(AgentClient) -> F) -> Option<Result<T, Status>>
    where
        F: Future<Output = Result<T, Status>>,
    {
        if self.route != Route::Agent {
            return None;
        }
        let client = self.agent_client().await?;
        // Storing the panel's own logs on a host is bookkeeping, not an operation on it.
        let trace = match kind {
            StreamKind::WriteUnitLog => None,
            kind => Some(self.wire_call(Transport::AgentRpc, kind).await),
        };
        let reply = call(client).await;
        let outcome = match &reply {
            Ok(_) => Outcome::Ok,
            Err(status) if status.code() == Code::Unimplemented => Outcome::Unsupported,
            Err(_) => Outcome::Err,
        };
        if let Some(trace) = trace {
            trace.finish(outcome);
        }
        match outcome {
            Outcome::Unsupported => None,
            _ => Some(reply),
        }
    }

    /// The host link, when this process is the one holding it.
    pub fn server_id(&self) -> u64 {
        self.server.id
    }

    pub async fn agent_client(&self) -> Option<AgentClient> {
        let registry = laravel::resolve::<AgentRegistry>().await.ok()?;
        registry.client(self.server.id)
    }

    async fn ssh_credentials(&self) -> Result<(Server, SshKey), String> {
        let mut server = self.server.clone();
        server::local::repair(&mut server)
            .await
            .map_err(|e| format!("Failed to provision local SSH key: {e}"))?;
        let key_id = server.ssh_key_id.ok_or(NO_KEY)?;
        let key = SshKey::query()
            .filter(SshKey::user_id.eq(server.user_id))
            .find_or_fail(key_id)
            .await
            .map_err(|e| format!("Failed to load SSH key: {e}"))?;
        Ok((server, key))
    }

    async fn ssh_session(&self) -> Result<&RusshSession, String> {
        self.session
            .get_or_try_init(|| async {
                let (server, key) = self.ssh_credentials().await?;
                ssh_agent::connect(&server, &key).await
            })
            .await
    }

    async fn ssh_exec(
        &self,
        request: AgentCommandRequest,
        output: mpsc::Sender<ExecStreamEvent>,
    ) -> Result<i32, String> {
        let mut trace = self.wire_call(Transport::SshFallback, StreamKind::ExecTask).await;
        trace.set_program(&request.program);
        let ran = self.ssh_exec_untraced(request, output).await;
        match &ran {
            Ok(code) => trace.exited(*code),
            Err(_) => trace.finish(Outcome::Err),
        }
        ran
    }

    async fn ssh_exec_untraced(
        &self,
        request: AgentCommandRequest,
        output: mpsc::Sender<ExecStreamEvent>,
    ) -> Result<i32, String> {
        let session = self.ssh_session().await?;
        let command = shell_join(&request.program, &request.args);
        let script = if self.server.needs_sudo() {
            format!("sudo -n {command}")
        } else {
            command
        };
        let timeout = Duration::from_secs(u64::from(request.timeout_seconds));
        let (code, _, _) = tokio::time::timeout(
            timeout,
            execute_russh_cmd_stream(session, &script, &request.stdin, Some(&output)),
        )
        .await
        .map_err(|_| format!("Command timed out after {}s", timeout.as_secs()))?
        .map_err(|e| format!("SSH command failed: {e}"))?;
        Ok(i32::try_from(code).unwrap_or(i32::MAX))
    }

    /// Direct `ExecTask` when this process holds the link, otherwise the mailbox row the owning
    /// web process dispatches.
    ///
    /// A host without the tool refuses before starting anything, so it is installed and the command
    /// sent once more.
    async fn agent_exec(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let error = match self.send_exec(request.clone(), output.clone()).await {
            Err(error) => error,
            done => return done,
        };
        let Some(tool) = HostTool::from_missing(&error.to_string()) else {
            return Err(error);
        };
        let failed = |reason: String| {
            ExecError::Agent(format!(
                "`{}` is missing on this server and could not be installed: {reason}",
                tool.program()
            ))
        };
        let shell = self.script_executor().await.map_err(failed)?;
        tool.ensure(&shell).await.map_err(|error| failed(error.to_string()))?;
        self.send_exec(request, output).await
    }

    async fn send_exec(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        match self.agent_client().await {
            Some(client) => {
                let mut trace = self.wire_call(Transport::AgentRpc, StreamKind::ExecTask).await;
                trace.set_program(&request.program);
                let task = ExecTaskRequest {
                    command: shell_join(&request.program, &request.args),
                    stdin: request.stdin,
                    timeout_seconds: request.timeout_seconds,
                    command_id: laravel::str::random(32),
                    detach: true,
                    ..Default::default()
                };
                trace.set_call(&task.command_id);
                let ran = run_over_link(self.server.id, client, Start::Exec(task), output).await;
                traced(trace, ran)
            }
            None => {
                let mut trace = self.wire_call(Transport::Mailbox, StreamKind::ExecTask).await;
                trace.set_program(&request.program);
                let kind = exec_kind(request.program, request.args, request.stdin)?;
                let timeout = request.timeout_seconds;
                let ran = exec_over_mailbox(self.server.id, kind, timeout, output, Some(&mut trace)).await;
                traced(trace, ran)
            }
        }
    }

    async fn agent_script(
        &self,
        request: AgentCommandRequest,
        output: mpsc::Sender<ExecStreamEvent>,
    ) -> ExecResult<i32> {
        let script = shell_join(&request.program, &request.args);
        match self.agent_client().await {
            Some(client) => {
                let mut trace = self.wire_call(Transport::AgentRpc, StreamKind::RunScript).await;
                trace.set_program(&request.program);
                let task = RunScriptRequest {
                    script,
                    stdin: request.stdin,
                    timeout_seconds: request.timeout_seconds,
                    command_id: laravel::str::random(32),
                    detach: true,
                };
                trace.set_call(&task.command_id);
                let ran = run_over_link(self.server.id, client, Start::Script(task), output).await;
                traced(trace, ran)
            }
            None => {
                let mut trace = self.wire_call(Transport::Mailbox, StreamKind::RunScript).await;
                trace.set_program(&request.program);
                let kind = CommandKind::Script {
                    script,
                    stdin: mailbox_stdin(request.stdin)?,
                };
                let timeout = request.timeout_seconds;
                let ran = exec_over_mailbox(self.server.id, kind, timeout, output, Some(&mut trace)).await;
                traced(trace, ran)
            }
        }
    }
}

/// Logs how a command ended, and hands its result on.
fn traced(trace: Trace, ran: ExecResult<i32>) -> ExecResult<i32> {
    match &ran {
        Ok(code) => trace.exited(*code),
        Err(ExecError::Agent(reason)) if reason == SCRIPTS_UNSUPPORTED => trace.finish(Outcome::Unsupported),
        Err(_) => trace.finish(Outcome::Err),
    }
    ran
}

fn exec_kind(program: String, args: Vec<String>, stdin: Vec<u8>) -> ExecResult<CommandKind> {
    Ok(CommandKind::Exec {
        program,
        args,
        stdin: mailbox_stdin(stdin)?,
    })
}

/// The mailbox row holds text, so binary input is refused rather than altered.
fn mailbox_stdin(stdin: Vec<u8>) -> ExecResult<Option<String>> {
    if stdin.is_empty() {
        return Ok(None);
    }
    String::from_utf8(stdin).map(Some).map_err(|_| {
        ExecError::Agent(
            "Binary input cannot be sent through the agent mailbox, which is used because this process \
             does not hold the agent link. Run the operation from the web process, or set the server's \
             transport to SSH."
                .into(),
        )
    })
}

// ---- agent -------------------------------------------------------------------------------------

enum Start {
    Exec(ExecTaskRequest),
    Script(RunScriptRequest),
    Task(RunTaskRequest),
}

impl Start {
    fn command_id(&self) -> &str {
        match self {
            Self::Exec(task) => &task.command_id,
            Self::Script(task) => &task.command_id,
            Self::Task(task) => &task.command_id,
        }
    }

    fn timeout_seconds(&self) -> u32 {
        match self {
            Self::Exec(task) => task.timeout_seconds,
            Self::Script(task) => task.timeout_seconds,
            Self::Task(task) => task.timeout_seconds,
        }
    }
}

/// Whether a failed call says the link broke, not that the host answered "no".
pub fn is_link_error(status: &Status) -> bool {
    matches!(
        status.code(),
        Code::Unavailable | Code::Unknown | Code::Cancelled | Code::Internal
    )
}

/// Starts a detached command and follows it to its end, rejoining it when the link drops.
/// Dropping the future kills the command.
async fn run_over_link(
    server_id: u64,
    client: AgentClient,
    start: Start,
    output: mpsc::Sender<ExecStreamEvent>,
) -> ExecResult<i32> {
    let timeout = Duration::from_secs(u64::from(start.timeout_seconds()));
    let command_id = start.command_id().to_string();
    let run = async {
        let mut abandoned = Context::current().map(|context| CancelRemote {
            server_id,
            command_id: command_id.clone(),
            context,
            armed: true,
        });
        let mut ended = false;
        let result = follow(server_id, &client, start, &command_id, &output, &mut ended).await;
        // Giving up on a lost link says nothing about the command, so the cancel stays armed.
        if ended && let Some(guard) = &mut abandoned {
            guard.armed = false;
        }
        result
    };
    tokio::time::timeout(timeout + Duration::from_secs(5), run)
        .await
        .map_err(|_| ExecError::Timeout {
            seconds: timeout.as_secs(),
        })?
}

async fn follow(
    server_id: u64,
    client: &AgentClient,
    start: Start,
    command_id: &str,
    output: &mpsc::Sender<ExecStreamEvent>,
    ended: &mut bool,
) -> ExecResult<i32> {
    let unsupported = match start {
        Start::Task(_) => TASKS_UNSUPPORTED,
        _ => SCRIPTS_UNSUPPORTED,
    };
    let refused = |status: Status| {
        ExecError::Agent(match status.code() {
            Code::Unimplemented => unsupported.to_string(),
            _ => status.message().to_string(),
        })
    };
    let opened = match start {
        Start::Exec(task) => client.exec_task(task).await,
        Start::Script(task) => client.run_script(task).await,
        Start::Task(task) => client.run_task(task).await,
    };
    let mut stream = match opened {
        Ok(stream) => Some(stream),
        Err(status) if is_link_error(&status) => None,
        Err(status) => {
            // Refused, so never started.
            *ended = true;
            return Err(refused(status));
        }
    };
    let mut last_seq = 0;
    loop {
        let mut current = match stream.take() {
            Some(current) => current,
            None => reattach(server_id, command_id, last_seq).await?,
        };
        loop {
            let frame = match current.message().await {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(status) if is_link_error(&status) => break,
                Err(status) => return Err(ExecError::Agent(status.message().to_string())),
            };
            last_seq = frame.seq.max(last_seq);
            if let Some(result) = deliver(frame, output).await {
                *ended = true;
                return result;
            }
        }
        // Not a busy loop against a link that is dead but not yet dropped from the registry.
        tokio::time::sleep(REATTACH_EVERY).await;
    }
}

/// `Some` once the command has ended.
async fn deliver(frame: ExecTaskOutput, output: &mpsc::Sender<ExecStreamEvent>) -> Option<ExecResult<i32>> {
    match frame.kind {
        ExecTaskOutputKind::Stdout => {
            let _ = output.send(ExecStreamEvent::Stdout(frame.data)).await;
        }
        ExecTaskOutputKind::Stderr => {
            let _ = output.send(ExecStreamEvent::Stderr(frame.data)).await;
        }
        ExecTaskOutputKind::Exit => return Some(Ok(frame.exit_code)),
        ExecTaskOutputKind::Error => return Some(Err(ExecError::Agent(frame.error))),
        ExecTaskOutputKind::Unspecified => {}
    }
    None
}

/// Waits for the host to link again and rejoins the command after `after_seq`.
async fn reattach(server_id: u64, command_id: &str, after_seq: u64) -> ExecResult<Streaming<ExecTaskOutput>> {
    let registry = laravel::resolve::<AgentRegistry>()
        .await
        .map_err(|error| ExecError::Agent(error.to_string()))?;
    let grace = laravel::config().section::<Timeouts>().agent_reattach();
    let deadline = tokio::time::Instant::now() + grace;
    while tokio::time::Instant::now() < deadline {
        if let Some(client) = registry.client(server_id) {
            let request = AttachExecRequest {
                command_id: command_id.to_string(),
                after_seq,
            };
            match client.attach_exec(request).await {
                Ok(stream) => return Ok(stream),
                Err(status) if is_link_error(&status) => {}
                Err(status) => {
                    return Err(ExecError::Agent(format!("Agent disconnected: {}", status.message())));
                }
            }
        }
        tokio::time::sleep(REATTACH_EVERY).await;
    }
    Err(ExecError::Agent("Agent disconnected.".into()))
}

/// Kills the host command when its caller stops waiting, once the host is reachable.
struct CancelRemote {
    server_id: u64,
    command_id: String,
    context: Context,
    armed: bool,
}

impl Drop for CancelRemote {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (server_id, command_id) = (self.server_id, std::mem::take(&mut self.command_id));
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(self.context.clone().scope(async move {
                let Ok(registry) = laravel::resolve::<AgentRegistry>().await else {
                    return;
                };
                let deadline = tokio::time::Instant::now() + CANCEL_WINDOW;
                while tokio::time::Instant::now() < deadline {
                    if let Some(client) = registry.client(server_id) {
                        let request = CancelExecRequest {
                            command_id: command_id.clone(),
                        };
                        match client.cancel_exec(request).await {
                            Err(status) if is_link_error(&status) => {}
                            _ => return,
                        }
                    }
                    tokio::time::sleep(REATTACH_EVERY).await;
                }
            }));
        }
    }
}

async fn upload_over_link(client: &AgentClient, destination: &str, bytes: Vec<u8>) -> Result<(), String> {
    let header = FileUploadHeader {
        destination: destination.to_string(),
        total_size: bytes.len() as u64,
        checksum_sha256: agent::releases::hex_digest(&bytes),
    };
    client
        .upload_file(header, &bytes)
        .await
        .map(drop)
        .map_err(|status| format!("Upload failed: {}", status.message()))
}

/// Mailbox fallback: queue an `exec` row and poll it; output arrives as one chunk at the end.
async fn exec_over_mailbox(
    server_id: u64,
    kind: CommandKind,
    timeout_seconds: u32,
    output: mpsc::Sender<ExecStreamEvent>,
    trace: Option<&mut Trace>,
) -> ExecResult<i32> {
    let payload = serde_json::to_string(&kind).map_err(|e| ExecError::Agent(e.to_string()))?;
    let command = create!(AgentCommand {
        server_id: server_id,
        kind: kind.name(),
        payload: payload.as_str(),
    })
    .await
    .map_err(|e| ExecError::Agent(e.to_string()))?;
    if let Some(trace) = trace {
        trace.set_call(&command.id.to_string());
    }

    // Dropping this future (a cancelled deployment, or the timeout below) must stop the host work...
    let mut abandoned = Context::current().map(|context| CancelOnDrop {
        command_id: command.id,
        context,
        armed: true,
    });

    let timeout = Duration::from_secs(u64::from(timeout_seconds.max(1)));
    let deadline = tokio::time::Instant::now() + timeout;
    let mut offline_since: Option<tokio::time::Instant> = None;
    // How much of the output has already been streamed, so each poll sends only what is new.
    let mut sent = Delivered::default();
    loop {
        let current = AgentCommand::query()
            .find_or_fail(command.id)
            .await
            .map_err(|e| ExecError::Agent(e.to_string()))?;

        if current.status.is_finished() {
            if let Some(guard) = &mut abandoned {
                guard.armed = false;
            }
            let exit = current
                .exit_code
                .unwrap_or(i32::from(current.status != AgentCommandStatus::Succeeded));
            let stored = log_files::read(current.log_path.as_deref()).await;
            let text = new_output(Some(&stored), &mut sent);
            if sent.lost > 0 && exit != 0 {
                let _ = output
                    .send(ExecStreamEvent::Stderr(truncation_error(sent.lost).into_bytes()))
                    .await;
            }
            let event = if exit == 0 {
                ExecStreamEvent::Stdout(text)
            } else {
                ExecStreamEvent::Stderr(text)
            };
            let _ = output.send(event).await;
            // A successful exit with part of its output missing must not read as a complete result.
            if sent.lost > 0 && exit == 0 {
                return Err(ExecError::Agent(truncation_error(sent.lost)));
            }
            return Ok(exit);
        }
        let stored = log_files::read(current.log_path.as_deref()).await;
        let fresh = new_output(Some(&stored), &mut sent);
        if !fresh.is_empty() {
            let _ = output.send(ExecStreamEvent::Stdout(fresh)).await;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ExecError::Timeout {
                seconds: timeout.as_secs(),
            });
        }
        if current.status == AgentCommandStatus::Pending {
            let live = Server::find(server_id)
                .await
                .map_err(|e| ExecError::Agent(e.to_string()))?
                .is_some_and(|server| agent::is_live(&server));
            if live {
                offline_since = None;
            } else if offline_since.get_or_insert_with(tokio::time::Instant::now).elapsed() >= OFFLINE_GRACE {
                return Err(ExecError::Agent(format!(
                    "Agent disconnected: the command was not picked up within {}s.",
                    OFFLINE_GRACE.as_secs()
                )));
            }
        } else {
            offline_since = None;
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

/// How far into a command's output stream the caller has been sent, and how much it never got
/// because the stored output outgrew its cap first.
#[derive(Default)]
struct Delivered {
    offset: u64,
    lost: u64,
}

fn truncation_error(lost: u64) -> String {
    format!(
        "Command output exceeded the {} KiB agent mailbox limit and {lost} bytes were lost.\n",
        MAX_OUTPUT_BYTES / 1024
    )
}

/// The output not yet delivered, cut at a character boundary.
fn new_output(output: Option<&str>, sent: &mut Delivered) -> Vec<u8> {
    let (dropped, kept) = split_truncated(output.unwrap_or_default());
    sent.lost += dropped.saturating_sub(sent.offset);
    let mut from = usize::try_from(sent.offset.saturating_sub(dropped))
        .unwrap_or(usize::MAX)
        .min(kept.len());
    while !kept.is_char_boundary(from) {
        from += 1;
    }
    // Never rewinds: an adopted command's output is reset and replayed from the start.
    sent.offset = sent.offset.max(dropped + kept.len() as u64);
    kept.as_bytes()[from..].to_vec()
}

struct CancelOnDrop {
    command_id: u64,
    context: Context,
    armed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (context, id) = (self.context.clone(), self.command_id);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(context.scope(async move {
                if let Err(error) = cancel_command(id).await {
                    tracing::warn!(id, %error, "Could not cancel the agent command");
                }
            }));
        }
    }
}

/// An unclaimed command is dropped outright; a claimed one is left for its owner to stop.
async fn cancel_command(id: u64) -> laravel::Result<()> {
    let log_path = log_files::LogKind::AgentCommand.path(id);
    log_files::write(&log_path, "Cancelled.").await?;
    update!(AgentCommand::query().filter(AgentCommand::id.eq(id) & AgentCommand::status.eq(AgentCommandStatus::Pending)) {
        status: AgentCommandStatus::Failed,
        log_path: Some(log_path.as_str()),
        finished_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;
    update!(AgentCommand::query().filter(
        AgentCommand::id.eq(id)
            & AgentCommand::status.is_in([AgentCommandStatus::Sent, AgentCommandStatus::Running])
    ) {
        status: AgentCommandStatus::Cancelling,
        updated_at: laravel::now(),
    })
    .await?;

    Ok(())
}

#[derive(Debug)]
struct PanelTransport {
    executor: ServerExecutor,
    context: Context,
    timeout_seconds: u32,
    /// Sent as a `RunScript`, which is not limited to the allow-listed programs.
    script: bool,
}

#[async_trait]
impl AgentTransport for PanelTransport {
    async fn execute(
        &self,
        mut request: AgentCommandRequest,
        output: mpsc::Sender<ExecStreamEvent>,
    ) -> ExecResult<i32> {
        // Builders stream without a deadline (`0`); the panel always has one.
        if request.timeout_seconds == 0 {
            request.timeout_seconds = self.timeout_seconds;
        }
        // The executor runs us on a bare tokio task, so re-enter the application for model access.
        self.context
            .clone()
            .scope(async {
                match self.executor.route {
                    Route::Agent if self.script => self.executor.agent_script(request, output).await,
                    Route::Agent => self.executor.agent_exec(request, output).await,
                    Route::Ssh => self.executor.ssh_exec(request, output).await.map_err(ExecError::Agent),
                }
            })
            .await
    }
}

// ---- terminal --------------------------------------------------------------------------------

/// An interactive PTY, whichever transport carries it.
pub struct Shell {
    kind: ShellKind,
}

enum ShellKind {
    Agent {
        input: mpsc::Sender<ShellMessage>,
        output: Mutex<mpsc::Receiver<Vec<u8>>>,
        exit: Arc<std::sync::Mutex<Option<i32>>>,
    },
    /// Docker Engine exec over SSH.
    Exec {
        input: mpsc::Sender<ExecInput>,
        output: Mutex<mpsc::Receiver<ExecEvent>>,
        exit: std::sync::Mutex<Option<i32>>,
    },
    Ssh {
        terminal: RusshTerminal,
        _session: Arc<OnceCell<RusshSession>>,
    },
}

impl Shell {
    pub fn transport(&self) -> &'static str {
        match self.kind {
            ShellKind::Agent { .. } => "agent",
            ShellKind::Ssh { .. } | ShellKind::Exec { .. } => "ssh",
        }
    }

    /// Next chunk of PTY output; `None` once the shell has ended.
    pub async fn read_next(&self) -> Option<Vec<u8>> {
        match &self.kind {
            ShellKind::Agent { output, .. } => output.lock().await.recv().await,
            ShellKind::Exec { output, exit, .. } => match output.lock().await.recv().await? {
                ExecEvent::Output(data) => Some(data),
                ExecEvent::Exit(code) => {
                    *exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
                    None
                }
            },
            ShellKind::Ssh { terminal, .. } => terminal.read_next().await,
        }
    }

    pub async fn write(&self, data: &[u8]) -> Result<(), String> {
        match &self.kind {
            ShellKind::Agent { input, .. } => send_shell(input, ShellMessage::Input(data.to_vec())).await,
            ShellKind::Exec { input, .. } => send_exec(input, ExecInput::Data(data.to_vec())).await,
            ShellKind::Ssh { terminal, .. } => terminal.write(data).await.map_err(|e| e.to_string()),
        }
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        match &self.kind {
            ShellKind::Agent { input, .. } => {
                let (cols, rows) = (cols.clamp(10, 500), rows.clamp(5, 200));
                send_shell(
                    input,
                    ShellMessage::Resize {
                        cols: cols.into(),
                        rows: rows.into(),
                    },
                )
                .await
            }
            ShellKind::Exec { input, .. } => {
                let (cols, rows) = (cols.clamp(10, 500), rows.clamp(5, 200));
                send_exec(input, ExecInput::Resize { cols, rows }).await
            }
            ShellKind::Ssh { terminal, .. } => terminal.resize(cols, rows).await.map_err(|e| e.to_string()),
        }
    }

    /// The shell's exit code once it has ended (not surfaced by an SSH PTY).
    pub fn exit_code(&self) -> Option<i32> {
        match &self.kind {
            ShellKind::Agent { exit, .. } => *exit.lock().unwrap_or_else(|e| e.into_inner()),
            ShellKind::Exec { exit, .. } => *exit.lock().unwrap_or_else(|e| e.into_inner()),
            ShellKind::Ssh { .. } => None,
        }
    }
}

async fn send_shell(input: &mpsc::Sender<ShellMessage>, message: ShellMessage) -> Result<(), String> {
    input
        .send(message)
        .await
        .map_err(|_| "The shell has ended.".to_string())
}

async fn send_exec(input: &mpsc::Sender<ExecInput>, message: ExecInput) -> Result<(), String> {
    input
        .send(message)
        .await
        .map_err(|_| "The shell has ended.".to_string())
}

/// What the browser terminal is: the host's own UTF-8 locale still wins over `lang`.
fn terminal_env() -> TerminalEnv {
    let color = |var: ColorVar| Some(var.value().to_string());
    TerminalEnv {
        term: color(ColorVar::Term),
        colorterm: color(ColorVar::ColorTerm),
        clicolor: color(ColorVar::CliColor),
        lang: Some(DEFAULT_LOCALE.to_string()),
    }
}

async fn open_agent_shell(
    client: AgentClient,
    container: Option<&str>,
    cols: u16,
    rows: u16,
    shell: Option<&str>,
) -> Result<Shell, String> {
    let (input, requests) = mpsc::channel::<ShellMessage>(64);
    let open = ShellOpen {
        container: container.unwrap_or_default().to_string(),
        shell: shell.unwrap_or_default().to_string(),
        cols: u32::from(cols.clamp(10, 500)),
        rows: u32::from(rows.clamp(5, 200)),
        env: terminal_env(),
    };

    let mut responses = client
        .shell(open, requests)
        .await
        .map_err(|status| format!("Shell unavailable: {}", status.message()))?;

    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>(64);
    let exit = Arc::new(std::sync::Mutex::new(None));
    let exit_slot = exit.clone();
    tokio::spawn(async move {
        while let Ok(Some(message)) = responses.message().await {
            match message {
                ShellMessage::Output(data) => {
                    if out_tx.send(data).await.is_err() {
                        return;
                    }
                }
                ShellMessage::Exit { exit_code } => {
                    *exit_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(exit_code);
                    return;
                }
                ShellMessage::Error { message } => {
                    let _ = out_tx.send(format!("\r\n[{message}]\r\n").into_bytes()).await;
                    return;
                }
                ShellMessage::Input(_) | ShellMessage::Resize { .. } | ShellMessage::Close => {}
            }
        }
    });

    Ok(Shell {
        kind: ShellKind::Agent {
            input,
            output: Mutex::new(out_rx),
            exit,
        },
    })
}

#[cfg(test)]
#[path = "executor_test.rs"]
mod tests;
