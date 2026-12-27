use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerExitStatus, DockerResult, DockerStreamEvent, core::ArgBuilder};
use tokio::sync::mpsc;

pub struct ComposeLogsBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    service: Option<String>,
}

impl<'a> ComposeLogsBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, service: impl Into<String>) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "logs"]),
            service: Some(service.into()),
        }
    }
    pub(crate) fn all(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "logs"]),
            service: None,
        }
    }
    pub fn print(&self) -> String {
        self.command().preview()
    }
    pub fn build_command_args(&self) -> Vec<String> {
        self.command().build()
    }
    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        self.cli.execute_stream(&self.command(), sender).await
    }
    pub async fn output(self) -> DockerResult<crate::docker::DockerOutput> {
        self.cli.execute(&self.command()).await
    }

    fn command(&self) -> ArgBuilder {
        let mut args = self.args.clone();
        if let Some(service) = &self.service {
            args.push(service);
        }
        args
    }
}

crate::impl_cli_builder_opts!(ComposeLogsBuilder);

docker_cmd! {
    impl ComposeLogsBuilder {
        flag follow = "--follow";
        display tail(usize) = "--tail";
        flag timestamps = "--timestamps";
        flag no_color = "--no-color";
        text since = "--since";
        text until = "--until";
        global project_directory = "--project-directory";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeLogsBuilder<'_> {
    fn build_str(&self) -> String {
        self.command().preview()
    }
}

#[cfg(test)]
#[path = "logs_test.rs"]
mod tests;
