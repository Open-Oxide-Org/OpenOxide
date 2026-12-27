use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerInfo, DockerResult, core::ArgBuilder};

pub struct SystemInfoBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> SystemInfoBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["info", "--format", "{{json .}}"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerInfo> {
        crate::docker::decode(self.cli.execute(&self.args).await?.stdout)
    }
}

crate::impl_builder_opts!(SystemInfoBuilder);

docker_cmd! {
    impl SystemInfoBuilder {
        text format = "--format";
    }
}
