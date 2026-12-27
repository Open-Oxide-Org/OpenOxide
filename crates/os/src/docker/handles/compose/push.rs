use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent, core::ArgBuilder};
use tokio::sync::mpsc;

pub struct ComposePushBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposePushBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "push"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        self.cli.execute_stream(&self.args, sender).await
    }
}

crate::impl_cli_builder_opts!(ComposePushBuilder);

docker_cmd! {
    impl ComposePushBuilder {
        arg service;
        flag ignore_push_failures = "--ignore-push-failures";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposePushBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
