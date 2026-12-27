use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerOutput, DockerResult, RmiMode, core::ArgBuilder};

pub struct DownBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> DownBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "down"]),
        }
    }
    pub fn rmi(mut self, kind: impl Into<RmiMode>) -> Self {
        let k: RmiMode = kind.into();
        self.args.pair("--rmi", k.as_str());
        self
    }
    pub fn print(&self) -> String {
        self.args.preview()
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
}

crate::impl_cli_builder_opts!(DownBuilder);

docker_cmd! {
    impl DownBuilder {
        flag volumes = "--volumes";
        flag remove_orphans = "--remove-orphans";
        display timeout(u32) = "--timeout";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for DownBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
