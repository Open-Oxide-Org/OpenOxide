use crate::docker::macros::docker_cmd;
use crate::docker::{ComposeContainer, DockerCli, DockerOutput, DockerResult, core::ArgBuilder};

pub struct ComposePsBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposePsBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "ps"]),
        }
    }
    pub fn print(&self) -> String {
        self.args.preview()
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }

    pub async fn list(mut self) -> DockerResult<Vec<ComposeContainer>> {
        self.args.pair("--format", "json");
        self.cli.execute_json_lines(&self.args).await
    }
}

crate::impl_cli_builder_opts!(ComposePsBuilder);

docker_cmd! {
    impl ComposePsBuilder {
        flag all = "--all";
        arg service;
        text filter = "--filter";
        text status = "--status";
        flag quiet = "--quiet";
        flag services = "--services";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposePsBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
