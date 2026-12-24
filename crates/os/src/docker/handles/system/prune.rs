use crate::docker::{DockerCli, DockerError, DockerOutput, DockerResult, core::ArgBuilder, macros::shell_preview};

pub struct DockerSystemPruneBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    until: Option<String>,
}

impl<'a> DockerSystemPruneBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["system", "prune", "--force"]),
            until: None,
        }
    }

    pub fn all(mut self, enabled: bool) -> Self {
        self.args.flag_if("--all", enabled);
        self
    }

    /// Also prune anonymous volumes. Docker rejects this together with `until`.
    pub fn volumes(mut self, enabled: bool) -> Self {
        self.args.flag_if("--volumes", enabled);
        self
    }

    pub fn until(mut self, until: impl Into<String>) -> Self {
        self.until = Some(until.into());
        self
    }

    pub fn filter(mut self, f: impl Into<String>) -> Self {
        self.args.pair("--filter", f.into());
        self
    }

    fn command(&self) -> ArgBuilder {
        let mut args = self.args.clone();
        if let Some(until) = &self.until {
            args.filter(format_args!("until={until}"));
        }
        args
    }

    pub fn print(&self) -> String {
        shell_preview(self.command())
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        let args = self.command();
        let tokens = args.clone().build();
        if tokens.iter().any(|arg| arg == "--volumes") && tokens.iter().any(|arg| arg.starts_with("until=")) {
            return Err(DockerError::Docker(
                "docker system prune does not support the until filter together with --volumes".into(),
            ));
        }
        self.cli.execute(&args).await
    }
}

crate::impl_cli_builder_opts!(DockerSystemPruneBuilder);

impl crate::exec::script::IntoCommand for DockerSystemPruneBuilder<'_> {
    fn build_str(&self) -> String {
        self.print()
    }
}
