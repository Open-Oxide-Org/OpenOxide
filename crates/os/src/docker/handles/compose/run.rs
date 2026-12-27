use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent, core::ArgBuilder};
use tokio::sync::mpsc;

pub struct ComposeRunBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    pub(crate) service: String,
}

impl<'a> ComposeRunBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, service: impl Into<String>) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "run"]),
            service: service.into(),
        }
    }

    pub async fn run(mut self, cmd: impl IntoIterator<Item = impl Into<String>>) -> DockerResult<DockerOutput> {
        self.args.push(&self.service);
        self.args.push_all(cmd.into_iter().map(Into::into));
        self.cli.execute(&self.args).await
    }
    pub async fn stream(
        mut self,
        cmd: impl IntoIterator<Item = impl Into<String>>,
        sender: mpsc::Sender<DockerStreamEvent>,
    ) -> DockerResult<DockerExitStatus> {
        self.args.push(&self.service);
        self.args.push_all(cmd.into_iter().map(Into::into));
        self.cli.execute_stream(&self.args, sender).await
    }
}

crate::impl_cli_builder_opts!(ComposeRunBuilder);

docker_cmd! {
    impl ComposeRunBuilder {
        flag build = "--build";
        flag detach = "--detach";
        text entrypoint = "--entrypoint";
        kv env = "--env";
        text publish = "--publish";
        flag rm = "--rm";
        flag service_ports = "--service-ports";
        text user = "--user";
        text workdir = "--workdir";
        text volume = "--volume";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeRunBuilder<'_> {
    fn build_str(&self) -> String {
        let mut a = self.args.clone();
        a.push(&self.service);
        a.preview()
    }
}
