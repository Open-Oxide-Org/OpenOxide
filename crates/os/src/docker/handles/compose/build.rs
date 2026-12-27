use crate::docker::macros::docker_cmd;
use crate::docker::{
    BuildProgress, DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent, core::ArgBuilder,
};
use tokio::sync::mpsc;

pub struct ComposeBuildBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposeBuildBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "build"]),
        }
    }
    pub fn progress(mut self, p: impl Into<BuildProgress>) -> Self {
        let progress: BuildProgress = p.into();
        self.args.pair("--progress", progress.as_str());
        self
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        self.cli.execute_stream(&self.args, sender).await
    }
}

crate::impl_cli_builder_opts!(ComposeBuildBuilder);

docker_cmd! {
    impl ComposeBuildBuilder {
        arg service;
        flag no_cache = "--no-cache";
        flag pull = "--pull";
        flag quiet = "--quiet";
        kv build_arg = "--build-arg";
        text ssh = "--ssh";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeBuildBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
