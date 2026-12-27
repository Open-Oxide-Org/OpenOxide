use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent, core::ArgBuilder};
use tokio::sync::mpsc;

pub struct ComposePullBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposePullBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "pull"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        self.cli.execute_stream(&self.args, sender).await
    }
}

crate::impl_cli_builder_opts!(ComposePullBuilder);

docker_cmd! {
    impl ComposePullBuilder {
        arg service;
        flag ignore_pull_failures = "--ignore-pull-failures";
        flag parallel = "--parallel";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposePullBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
