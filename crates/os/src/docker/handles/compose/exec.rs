use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent, core::ArgBuilder};
use tokio::sync::mpsc;

pub struct ComposeExecBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    pub(crate) service: String,
}

impl<'a> ComposeExecBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, service: impl Into<String>) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "exec"]),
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

crate::impl_cli_builder_opts!(ComposeExecBuilder);

docker_cmd! {
    impl ComposeExecBuilder {
        flag detach = "--detach";
        kv env = "--env";
        text user = "--user";
        text workdir = "--workdir";
        flag privileged = "--privileged";
        display index(u32) = "--index";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeExecBuilder<'_> {
    fn build_str(&self) -> String {
        let mut a = self.args.clone();
        a.push(&self.service);
        a.preview()
    }
}
