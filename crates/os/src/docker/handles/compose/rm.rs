use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerOutput, DockerResult, core::ArgBuilder};

pub struct ComposeRmBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposeRmBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "rm"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
}

crate::impl_cli_builder_opts!(ComposeRmBuilder);

docker_cmd! {
    impl ComposeRmBuilder {
        arg service;
        flag force = "--force";
        flag stop = "--stop";
        flag volumes = "-v";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeRmBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
