use crate::docker::{DockerOutput, DockerResult, client::DockerCli, core::ArgBuilder};

pub struct StackConfigBuilder<'a> {
    cli: &'a DockerCli,
    args: ArgBuilder,
}

impl<'a> StackConfigBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["stack", "config"]),
        }
    }

    pub fn compose_file(mut self, path: impl AsRef<str>) -> Self {
        self.args.pair("--compose-file", path);
        self
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
}
crate::impl_cli_builder_opts!(StackConfigBuilder);

impl crate::exec::script::IntoCommand for StackConfigBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
