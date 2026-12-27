use crate::docker::macros::docker_cmd;
use crate::docker::{
    DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent,
    core::{ArgBuilder, Cpu, Memory, Mount, Platform, Port},
    handles::containers::query::RestartPolicy,
};
use tokio::sync::mpsc;

pub struct ContainerCreate<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder, // all options
    pub(crate) image: String,
    pub(crate) command: Vec<String>,
}

impl<'a> ContainerCreate<'a> {
    pub(crate) fn new(cli: &'a DockerCli, image: impl Into<String>) -> Self {
        Self {
            cli,
            args: ArgBuilder::default(),
            image: image.into(),
            command: vec![],
        }
    }

    pub fn env(mut self, k: impl AsRef<str>, v: impl AsRef<str>) -> Self {
        self.args.env_var(k, v);
        self
    }
    pub fn envs(mut self, iter: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>) -> Self {
        for (k, v) in iter {
            self.args.env_var(k, v);
        }
        self
    }

    pub fn label(mut self, k: impl AsRef<str>, v: impl AsRef<str>) -> Self {
        self.args.label(k, v);
        self
    }
    pub fn labels(mut self, iter: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>) -> Self {
        for (k, v) in iter {
            self.args.label(k, v);
        }
        self
    }

    pub fn mount(mut self, m: Mount) -> Self {
        self.args.pair(m.flag_name(), m.to_string());
        self
    }

    /// Set a kernel sysctl inside the container (e.g. `net.ipv4.ip_forward=1`).
    pub fn sysctl(mut self, key: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        self.args
            .pair("--sysctl", format!("{}={}", key.as_ref(), value.as_ref()));
        self
    }

    pub fn health_interval(mut self, seconds: u32) -> Self {
        self.args.pair("--health-interval", format!("{seconds}s"));
        self
    }
    pub fn health_timeout(mut self, seconds: u32) -> Self {
        self.args.pair("--health-timeout", format!("{seconds}s"));
        self
    }

    pub fn entrypoint(mut self, ep: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args.pair(
            "--entrypoint",
            ep.into_iter().map(Into::into).collect::<Vec<_>>().join(" "),
        );
        self
    }
    pub fn command(mut self, cmd: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.command = cmd.into_iter().map(Into::into).collect();
        self
    }

    fn finalize(mut self, subcmd: &str) -> (ArgBuilder, &'a DockerCli) {
        let mut full = ArgBuilder::cmd(&["container", subcmd]);
        full.inherit_meta(&self.args);
        full.push_all(self.args.build());
        full.push(&self.image);
        full.push_all(self.command.drain(..));
        (full, self.cli)
    }

    /// Dry-run: print the full `docker container run …` command.
    pub fn print_run(&self) -> String {
        let mut a = ArgBuilder::cmd(&["container", "run"]);
        let opts = self.args.clone().build();
        a.push_all(opts);
        a.push(&self.image);
        a.push_all(self.command.clone());
        a.preview()
    }

    /// The arguments [`run`](Self::run) passes to `docker`.
    pub fn argv(&self) -> Vec<String> {
        let mut a = ArgBuilder::cmd(&["container", "run"]);
        a.push_all(self.args.clone().build());
        a.push(&self.image);
        a.push_all(self.command.clone());
        a.build()
    }

    /// `docker container create …` — returns the new container ID.
    pub async fn create(self) -> DockerResult<String> {
        let cli = self.cli;
        let (args, _) = self.finalize("create");
        Ok(cli.execute(&args).await?.stdout.trim().to_string())
    }

    /// `docker container run …`
    pub async fn run(self) -> DockerResult<DockerOutput> {
        let (args, cli) = self.finalize("run");
        cli.execute(&args).await
    }

    /// `docker container run …` — streaming output.
    pub async fn run_stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        let (args, cli) = self.finalize("run");
        cli.execute_stream(&args, sender).await
    }
}
crate::impl_builder_opts!(ContainerCreate);

docker_cmd! {
    impl ContainerCreate {
        text name = "--name";
        text hostname = "--hostname";
        text workdir = "--workdir";
        text user = "--user";
        text network = "--network";
        display publish(Port) = "--publish";
        display memory(Memory) = "--memory";
        display cpus(Cpu) = "--cpus";
        display restart(RestartPolicy) = "--restart";
        /// The soft limit Docker reclaims towards when the host runs low.
        display memory_reservation(Memory) = "--memory-reservation";
        /// Seconds `docker stop` waits before killing the container.
        display stop_timeout(u32) = "--stop-timeout";
        value log_driver = "--log-driver";
        /// Docker itself runs this with the container's shell.
        value health_cmd = "--health-cmd";
        display health_retries(u32) = "--health-retries";
        display platform(Platform) = "--platform";
        /// Allocate a pseudo-TTY. Pass `std::io::IsTerminal::is_terminal(&std::io::stdin())`.
        switch tty = "--tty";
        flag interactive = "--interactive";
        flag detach = "--detach";
        flag rm = "--rm";
        flag privileged = "--privileged";
        flag init = "--init";
        text cap_add = "--cap-add";
        text cap_drop = "--cap-drop";
        text add_host = "--add-host";
        text dns = "--dns";
        text shm_size = "--shm-size";
        text security_opt = "--security-opt";
        text device = "--device";
        text network_alias = "--network-alias";
        /// Join the host PID namespace (`--pid=host`), used by the Agent's
        /// host-shell helper to reach PID 1 for `nsenter`.
        text pid = "--pid";
    }
}

impl crate::exec::script::IntoCommand for ContainerCreate<'_> {
    /// Renders `docker container run <flags> <image> <command…>` with every
    /// token shell-quoted, so mount specs and command strings survive
    /// embedding in a [`crate::exec::script::ScriptPipeline`].
    fn build_str(&self) -> String {
        use crate::exec::script::shell_single_quote;
        let mut parts: Vec<String> = vec!["docker".into(), "container".into(), "run".into()];
        parts.extend(self.args.clone().build().iter().map(|a| shell_single_quote(a)));
        parts.push(shell_single_quote(&self.image));
        parts.extend(self.command.iter().map(|a| shell_single_quote(a)));
        parts.join(" ")
    }
}
