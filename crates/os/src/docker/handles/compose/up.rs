use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent, core::ArgBuilder};
use tokio::sync::mpsc;

pub struct UpBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> UpBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "up"]),
        }
    }
    pub fn pull_always(mut self) -> Self {
        self.args.pair("--pull", "always");
        self
    }
    pub fn scale(mut self, service: impl AsRef<str>, n: u32) -> Self {
        self.args.pair("--scale", format!("{}={}", service.as_ref(), n));
        self
    }
    pub fn print(&self) -> String {
        self.args.preview()
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        self.cli.execute_stream(&self.args, sender).await
    }
}

crate::impl_cli_builder_opts!(UpBuilder);

docker_cmd! {
    impl UpBuilder {
        arg service;
        flag detach = "--detach";
        flag build = "--build";
        flag no_build = "--no-build";
        flag no_deps = "--no-deps";
        flag remove_orphans = "--remove-orphans";
        flag force_recreate = "--force-recreate";
        flag no_recreate = "--no-recreate";
        flag no_start = "--no-start";
        flag quiet_pull = "--quiet-pull";
        flag abort_on_container_exit = "--abort-on-container-exit";
        flag wait = "--wait";
        display timeout(u32) = "--timeout";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for UpBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
