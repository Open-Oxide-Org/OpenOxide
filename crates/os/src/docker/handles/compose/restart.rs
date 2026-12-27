use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerOutput, DockerResult, core::ArgBuilder};

pub struct ComposeRestartBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposeRestartBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, services: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut args = ArgBuilder::cmd(&["compose", "restart"]);
        for s in services {
            args.push(s.into());
        }
        Self { cli, args }
    }
    pub fn print(&self) -> String {
        self.args.preview()
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
}

crate::impl_cli_builder_opts!(ComposeRestartBuilder);

docker_cmd! {
    impl ComposeRestartBuilder {
        display timeout(u32) = "--timeout";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeRestartBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
