use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerOutput, DockerResult, core::ArgBuilder};

pub struct ComposeStartBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposeStartBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "start"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
}

crate::impl_cli_builder_opts!(ComposeStartBuilder);

docker_cmd! {
    impl ComposeStartBuilder {
        arg service;
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeStartBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
