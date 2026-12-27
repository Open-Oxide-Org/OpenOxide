use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerOutput, DockerResult, core::ArgBuilder};

pub struct ComposeStopBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposeStopBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "stop"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
}

crate::impl_cli_builder_opts!(ComposeStopBuilder);

docker_cmd! {
    impl ComposeStopBuilder {
        arg service;
        display timeout(u32) = "--timeout";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeStopBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
