use super::query::DockerQuery;
use super::{DockerError, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent};
use crate::exec::{CommandExecutor, LocalExecutor, RemoteExecutor, SshAuth, SshHostKey};
use serde::de::DeserializeOwned;
use std::{
    ffi::OsStr,
    future::Future,
    path::PathBuf,
    sync::{Arc, RwLock},
};
use tokio::{process::Command, sync::mpsc};
use tokio_util::sync::CancellationToken;

pub type RemoteDockerConfig = RemoteExecutor;
pub type RemoteHostKey = SshHostKey;

#[derive(Clone, Debug)]
pub struct DockerCli {
    executor: CommandExecutor,
    executable: String,
    global_args: Vec<String>,
    registry_auth: Arc<RwLock<Option<String>>>,
    api_socket: Option<String>,
}
impl Default for DockerCli {
    fn default() -> Self {
        Self::new_local()
    }
}
impl DockerCli {
    pub(crate) fn set_registry_auth(&self, auth: String) {
        if let Ok(mut value) = self.registry_auth.write() {
            *value = Some(auth);
        }
    }
    pub(crate) fn api_socket_path(&self) -> DockerResult<&str> {
        // `--host` and `--context` select a daemon the local socket is not.
        if !self.global_args.is_empty() {
            return Err(DockerError::Docker(
                "with_host() / with_context() only apply to the docker CLI; remove .api()".into(),
            ));
        }
        match &self.executor {
            crate::exec::CommandExecutor::Local(_) => Ok(self.api_socket.as_deref().unwrap_or("/var/run/docker.sock")),
            crate::exec::CommandExecutor::Remote(_) => Err(DockerError::Docker(
                "remote Docker API tunneling was removed; use an Agent executor".into(),
            )),
            crate::exec::CommandExecutor::Agent(_) => Err(DockerError::Docker(
                "direct Docker API access is local-only; run the Docker command through the Agent executor".into(),
            )),
        }
    }
    pub(crate) async fn api_json_request(&self, path: &str, body: serde_json::Value) -> DockerResult<DockerOutput> {
        let api = super::DockerApi::new(self.api_socket_path()?);
        let payload = api
            .request_with_auth("POST", path, Some(serde_json::to_vec(&body).unwrap().into()), None)
            .await?;
        Ok(DockerOutput {
            status: crate::exec::ExecExitStatus::Api(200),
            stdout: String::from_utf8_lossy(&payload).into_owned(),
            stderr: String::new(),
        })
    }
    pub(crate) async fn api_bytes_request(
        &self,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        content_type: &str,
    ) -> DockerResult<Vec<u8>> {
        let api = super::DockerApi::new(self.api_socket_path()?);
        Ok(api
            .request_with_type(method, path, body.map(Into::into), content_type)
            .await?
            .to_vec())
    }
    pub(crate) async fn api_get_json(&self, path: &str) -> DockerResult<serde_json::Value> {
        let bytes = self.api_bytes_request("GET", path, None, "application/json").await?;
        super::decode(bytes)
    }
    pub fn new() -> Self {
        Self::new_local()
    }

    pub fn system(&self) -> super::handles::SystemHandle<'_> {
        super::handles::SystemHandle(self)
    }

    pub fn new_local() -> Self {
        Self {
            executor: CommandExecutor::Local(LocalExecutor::new()),
            executable: "docker".into(),
            global_args: vec![],
            registry_auth: Default::default(),
            api_socket: None,
        }
    }
    pub fn from_executor(executor: CommandExecutor) -> Self {
        Self {
            executor,
            executable: "docker".into(),
            global_args: vec![],
            registry_auth: Default::default(),
            api_socket: None,
        }
    }
    pub fn from_optional_executor(executor: Option<CommandExecutor>) -> Self {
        match executor {
            Some(exec) => Self::from_executor(exec),
            None => Self::new_local(),
        }
    }

    pub fn with_executable(executable: impl Into<PathBuf>) -> Self {
        Self {
            executor: CommandExecutor::Local(LocalExecutor::new()),
            executable: executable.into().to_string_lossy().into_owned(),
            global_args: vec![],
            registry_auth: Default::default(),
            api_socket: None,
        }
    }
    pub fn new_remote(
        host: impl Into<String>,
        port: u16,
        username: impl Into<String>,
        auth: SshAuth,
        host_key: SshHostKey,
    ) -> Self {
        Self::from_remote_executor(RemoteExecutor::new(host, port, username, auth, host_key))
    }
    pub fn from_remote_executor(executor: RemoteExecutor) -> Self {
        Self {
            executor: CommandExecutor::Remote(Box::new(executor)),
            executable: "docker".into(),
            global_args: vec![],
            registry_auth: Default::default(),
            api_socket: None,
        }
    }
    pub fn with_remote_sudo(mut self) -> Self {
        if let CommandExecutor::Remote(remote) = self.executor {
            self.executor = CommandExecutor::Remote(Box::new(remote.with_sudo()));
        }
        self
    }
    pub fn with_remote_sudo_password(mut self, password: impl Into<String>) -> Self {
        if let CommandExecutor::Remote(remote) = self.executor {
            self.executor = CommandExecutor::Remote(Box::new(remote.with_sudo_password(password)));
        }
        self
    }
    /// The Unix socket `.api()` talks to, when it is not `/var/run/docker.sock` (rootless Docker).
    pub fn with_api_socket(mut self, path: impl Into<String>) -> Self {
        self.api_socket = Some(path.into());
        self
    }
    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.global_args.extend(["--host".into(), host.into()]);
        self
    }
    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.global_args.extend(["--context".into(), context.into()]);
        self
    }
    pub fn command<I, S>(&self, args: I) -> DockerResult<Command>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        match &self.executor {
            CommandExecutor::Local(local) => {
                let arguments = self.arguments(args);
                Ok(local.command(&self.executable, arguments))
            }
            CommandExecutor::Remote(_) => Err(DockerError::Docker(
                "a local process cannot be created for a remote client; use run_stream".into(),
            )),
            CommandExecutor::Agent(_) => Err(DockerError::Docker(
                "a local process cannot be created for an agent client; use run_stream".into(),
            )),
        }
    }
    pub async fn run<I, S>(&self, args: I) -> DockerResult<DockerOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args = self.arguments(args);
        self.executor.run(&self.executable, args).await
    }
    pub async fn run_cancelled<I, S>(&self, args: I, cancel: &CancellationToken) -> DockerResult<DockerOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args = self.arguments(args);
        self.executor.run_cancelled(&self.executable, args, cancel).await
    }
    pub async fn run_with_stdin<I, S>(&self, args: I, stdin: impl AsRef<[u8]>) -> DockerResult<DockerOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args = self.arguments(args);
        self.executor.run_with_stdin(&self.executable, args, stdin).await
    }
    pub async fn run_bytes<I, S>(&self, args: I) -> DockerResult<crate::exec::ExecBytesOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args = self.arguments(args);
        self.executor.run_bytes(&self.executable, args).await
    }
    pub async fn run_stream<I, S>(
        &self,
        args: I,
        sender: mpsc::Sender<DockerStreamEvent>,
    ) -> DockerResult<DockerExitStatus>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args = self.arguments(args);
        self.executor.run_stream(&self.executable, args, sender).await
    }
    pub async fn run_stream_cancelled<I, S>(
        &self,
        args: I,
        sender: mpsc::Sender<DockerStreamEvent>,
        cancel: &CancellationToken,
    ) -> DockerResult<DockerExitStatus>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args = self.arguments(args);
        self.executor
            .run_stream_cancelled(&self.executable, args, sender, cancel)
            .await
    }
    fn arguments<I, S>(&self, args: I) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.global_args
            .iter()
            .cloned()
            .chain(args.into_iter().map(|v| v.as_ref().to_string_lossy().into_owned()))
            .collect()
    }
    pub(crate) async fn json<T: DeserializeOwned>(&self, args: &[&str]) -> DockerResult<T> {
        super::decode(self.run(args).await?.stdout)
    }
    pub(crate) async fn json_cancelled<T: DeserializeOwned>(
        &self,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> DockerResult<T> {
        super::decode(self.run_cancelled(args, cancel).await?.stdout)
    }
    pub(crate) async fn json_lines<T: DeserializeOwned>(&self, args: &[&str]) -> DockerResult<Vec<T>> {
        parse_json_lines(&self.run(args).await?.stdout)
    }

    pub async fn execute(&self, builder: &crate::exec::ArgBuilder) -> DockerResult<DockerOutput> {
        let args = builder.clone().build();
        if builder.api {
            return self.execute_api(builder, &args).await;
        }
        tracing::debug!(command = ?args, "running docker command");
        with_retry(builder, builder.retry_limit, || async {
            match &builder.cancel_token {
                Some(cancel) => self.run_cancelled(&args, cancel).await,
                None => self.run(&args).await,
            }
        })
        .await
    }

    /// [`Self::execute`] with bytes piped to the command and variables set on its process.
    pub(crate) async fn execute_process(
        &self,
        builder: &crate::exec::ArgBuilder,
        env: &[(String, String)],
        stdin: Option<&[u8]>,
    ) -> DockerResult<DockerOutput> {
        let mut args = self.arguments(builder.clone().build());
        let program = if env.is_empty() {
            self.executable.clone()
        } else {
            let mut full: Vec<String> = env.iter().map(|(key, value)| format!("{key}={value}")).collect();
            full.push(self.executable.clone());
            full.append(&mut args);
            args = full;
            "env".to_owned()
        };
        with_retry(builder, builder.retry_limit, || async {
            match (stdin, &builder.cancel_token) {
                (Some(stdin), Some(cancel)) => {
                    self.executor
                        .run_with_stdin_cancelled(&program, args.clone(), stdin, cancel)
                        .await
                }
                (Some(stdin), None) => self.executor.run_with_stdin(&program, args.clone(), stdin).await,
                (None, Some(cancel)) => self.executor.run_cancelled(&program, args.clone(), cancel).await,
                (None, None) => self.executor.run(&program, args.clone()).await,
            }
        })
        .await
    }

    fn registry_auth(&self) -> Option<String> {
        self.registry_auth.read().ok().and_then(|value| value.clone())
    }

    async fn execute_api(&self, builder: &crate::exec::ArgBuilder, args: &[String]) -> DockerResult<DockerOutput> {
        let api = super::DockerApi::new(self.api_socket_path()?);
        let auth = self.registry_auth();
        // Creating or changing something twice is worse than reporting the first failure.
        let retries = builder.retry_limit.filter(|_| super::api::run::is_repeatable(args));
        with_retry(builder, retries, || async {
            unless_cancelled(builder, super::api::run::execute(&api, args, auth.as_deref())).await
        })
        .await
    }

    pub async fn execute_stream(
        &self,
        builder: &crate::exec::ArgBuilder,
        sender: mpsc::Sender<DockerStreamEvent>,
    ) -> DockerResult<DockerExitStatus> {
        let args = builder.clone().build();
        if builder.api {
            let api = super::DockerApi::new(self.api_socket_path()?);
            let auth = self.registry_auth();
            let stream = super::api::run::execute_stream(&api, &args, auth.as_deref(), sender);
            return unless_cancelled(builder, stream).await;
        }
        with_retry(builder, builder.retry_limit, || async {
            match &builder.cancel_token {
                Some(cancel) => self.run_stream_cancelled(&args, sender.clone(), cancel).await,
                None => self.run_stream(&args, sender.clone()).await,
            }
        })
        .await
    }

    pub(crate) async fn execute_json_lines<T: DeserializeOwned>(
        &self,
        builder: &crate::exec::ArgBuilder,
    ) -> DockerResult<Vec<T>> {
        parse_json_lines(&self.execute(builder).await?.stdout)
    }

    /// Return a typesafe fluent query / command builder backed by this client.
    ///
    /// # Example
    /// ```rust,no_run
    /// use oxos::docker::DockerCli;
    /// use oxos::docker::query::filter::{ContainerFilter, ContainerStatus};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let docker = DockerCli::new_local();
    /// let containers = docker
    ///     .query()
    ///     .containers()
    ///     .all()
    ///     .filter(ContainerFilter::Status(ContainerStatus::Running))
    ///     .list()
    ///     .await?;
    /// # let _ = containers;
    ///
    /// let id = docker
    ///     .query()
    ///     .create_container("nginx:latest")
    ///     .name("web")
    ///     .network("bridge")
    ///     .publish(8080, 80)
    ///     .tty(std::io::IsTerminal::is_terminal(&std::io::stdin()))
    ///     .create()
    ///     .await?;
    /// # let _ = id;
    /// # Ok(())
    /// # }
    /// ```
    pub fn query(&self) -> DockerQuery<'_> {
        DockerQuery::new(self)
    }

    pub fn swarm(&self) -> crate::docker::handles::SwarmHandle<'_> {
        crate::docker::handles::SwarmHandle::new(self)
    }

    pub fn tasks(&self) -> crate::docker::handles::TasksHandle<'_> {
        crate::docker::handles::TasksHandle::new(self)
    }

    pub fn nodes(&self) -> crate::docker::handles::NodesHandle<'_> {
        crate::docker::handles::NodesHandle::new(self)
    }

    pub fn stacks(&self) -> crate::docker::handles::StacksHandle<'_> {
        crate::docker::handles::StacksHandle::new(self)
    }

    pub fn secrets(&self) -> crate::docker::handles::SecretsHandle<'_> {
        crate::docker::handles::SecretsHandle::new(self)
    }

    pub fn configs(&self) -> crate::docker::handles::ConfigsHandle<'_> {
        crate::docker::handles::ConfigsHandle::new(self)
    }

    pub fn services(&self) -> crate::docker::handles::ServicesHandle<'_> {
        crate::docker::handles::ServicesHandle::new(self)
    }

    pub fn containers(&self) -> crate::docker::handles::ContainerHandle<'_> {
        crate::docker::handles::ContainerHandle(self)
    }

    pub fn container(&self, id: impl Into<String>) -> crate::docker::handles::ContainerResource<'_> {
        crate::docker::handles::ContainerResource::new(self, id)
    }

    pub fn images(&self) -> crate::docker::handles::ImageHandle<'_> {
        crate::docker::handles::ImageHandle(self)
    }

    pub fn image(&self, id: impl Into<String>) -> crate::docker::handles::ImageResource<'_> {
        crate::docker::handles::ImageResource::new(self, id)
    }

    pub fn networks(&self) -> crate::docker::handles::NetworkHandle<'_> {
        crate::docker::handles::NetworkHandle(self)
    }

    pub fn network(&self, name: impl Into<String>) -> crate::docker::handles::NetworkResource<'_> {
        crate::docker::handles::NetworkResource::new(self, name)
    }

    pub fn volumes(&self) -> crate::docker::handles::VolumeHandle<'_> {
        crate::docker::handles::VolumeHandle(self)
    }

    pub fn volume(&self, name: impl Into<String>) -> crate::docker::handles::VolumeResource<'_> {
        crate::docker::handles::VolumeResource::new(self, name)
    }

    pub fn compose(&self) -> crate::docker::handles::ComposeHandle<'_> {
        crate::docker::handles::ComposeHandle(self)
    }
}

async fn cancelled(builder: &crate::exec::ArgBuilder) {
    match &builder.cancel_token {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

/// Drops an Engine API request when the builder's token fires. The CLI instead hands the token to
/// its executor, which has a process to kill.
async fn unless_cancelled<T>(
    builder: &crate::exec::ArgBuilder,
    work: impl Future<Output = DockerResult<T>>,
) -> DockerResult<T> {
    tokio::select! {
        biased;
        _ = cancelled(builder) => Err(crate::exec::ExecError::StreamCancelled),
        result = work => result,
    }
}

/// Runs `attempt`, again after a growing wait while the failure is transient. Cancelling ends the
/// wait as well as the work.
async fn with_retry<T, Fut>(
    builder: &crate::exec::ArgBuilder,
    retries: Option<u32>,
    mut attempt: impl FnMut() -> Fut,
) -> DockerResult<T>
where
    Fut: Future<Output = DockerResult<T>>,
{
    let mut attempts = 0;
    loop {
        attempts += 1;
        if builder
            .cancel_token
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(crate::exec::ExecError::StreamCancelled);
        }
        match attempt().await {
            Err(error)
                if attempts <= retries.unwrap_or(0)
                    && crate::docker::error::is_transient_docker_error(&error.to_string()) =>
            {
                let wait = std::time::Duration::from_secs(2 * u64::from(attempts));
                unless_cancelled(builder, async {
                    tokio::time::sleep(wait).await;
                    Ok(())
                })
                .await?;
            }
            result => return result,
        }
    }
}

/// Longest part of a bad row quoted back in the error.
const QUOTED_LINE_CHARS: usize = 200;

/// Decodes `--format json` output: one object per line, a single object, or an array.
/// A row that does not decode fails the whole listing, so it is never mistaken for an empty one.
pub fn parse_json_lines<T: DeserializeOwned>(stdout: &str) -> DockerResult<Vec<T>> {
    let kept = stdout
        .lines()
        .filter(|line| !line.trim().is_empty() && !is_cli_diagnostic(line))
        .collect::<Vec<_>>();
    let text = kept.join("\n");
    let text = text.trim();
    if text.starts_with('[')
        && let Ok(items) = serde_json::from_str::<Vec<T>>(text)
    {
        return Ok(items);
    }
    if text.starts_with('{')
        && let Ok(item) = serde_json::from_str::<T>(text)
    {
        return Ok(vec![item]);
    }
    kept.iter()
        .map(|line| {
            super::decode::<T>(line).map_err(|error| {
                let quoted = line.chars().take(QUOTED_LINE_CHARS).collect::<String>();
                crate::exec::ExecError::InvalidData(format!("unreadable docker output row ({error}): {quoted}"))
            })
        })
        .collect()
}

/// Notices the docker CLI writes to stderr, which some transports deliver together with stdout.
fn is_cli_diagnostic(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("WARNING:")
        || line.starts_with("WARN[")
        || (line.starts_with("time=\"") && line.contains("level=warning"))
        || line.starts_with("Nothing found in stack:")
}
