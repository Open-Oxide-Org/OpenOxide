use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerExitStatus, DockerResult, DockerStreamEvent, core::ArgBuilder};
use tokio::sync::mpsc;

pub struct SystemEventsBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> SystemEventsBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["system", "events"]),
        }
    }

    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        self.cli.execute_stream(&self.args, sender).await
    }
}

crate::impl_builder_opts!(SystemEventsBuilder);

docker_cmd! {
    impl SystemEventsBuilder {
        text filter = "--filter";
        text since = "--since";
        text until = "--until";
        text format = "--format";
    }
}
