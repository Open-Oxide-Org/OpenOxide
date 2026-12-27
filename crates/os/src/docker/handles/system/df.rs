use crate::docker::{
    DockerCli, DockerDiskUsage, DockerDiskUsageDetail, DockerError, DockerResult, core::ArgBuilder,
    macros::shell_preview, parse_disk_usage_json, parse_disk_usage_table, parse_json_lines,
};

pub struct DockerSystemDfBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> DockerSystemDfBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["system", "df"]),
        }
    }

    /// Per-object sizes. Slow on a busy daemon, since it measures every volume.
    pub fn verbose(mut self) -> DockerSystemDfVerboseBuilder<'a> {
        self.args.flag("--verbose");
        DockerSystemDfVerboseBuilder(self)
    }

    fn json_command(&self) -> ArgBuilder {
        let mut args = self.args.clone();
        // The template form also works before Docker 23, where `--format json` prints "json".
        args.pair("--format", "{{json .}}");
        args
    }

    pub fn print(&self) -> String {
        shell_preview(self.json_command())
    }

    /// Falls back to parsing the plain table when the CLI has no `--format` for `system df`.
    pub async fn run(self) -> DockerResult<DockerDiskUsage> {
        let (stdout, parse): (_, fn(&str) -> Option<DockerDiskUsage>) =
            match self.cli.execute(&self.json_command()).await {
                Ok(output) => (output.stdout, parse_disk_usage_json),
                Err(error) if is_unsupported_format(&error.to_string()) => {
                    (self.cli.execute(&self.args).await?.stdout, parse_disk_usage_table)
                }
                Err(error) => return Err(error),
            };
        parse(&stdout).ok_or_else(|| DockerError::Docker(format!("unrecognized docker system df output: {stdout}")))
    }
}

fn is_unsupported_format(message: &str) -> bool {
    message.contains("unknown flag: --format") || message.contains("flag provided but not defined")
}

crate::impl_cli_builder_opts!(DockerSystemDfBuilder);

impl crate::exec::script::IntoCommand for DockerSystemDfBuilder<'_> {
    fn build_str(&self) -> String {
        self.print()
    }
}

pub struct DockerSystemDfVerboseBuilder<'a>(DockerSystemDfBuilder<'a>);

impl DockerSystemDfVerboseBuilder<'_> {
    pub fn print(&self) -> String {
        self.0.print()
    }

    pub async fn run(self) -> DockerResult<DockerDiskUsageDetail> {
        let stdout = self.0.cli.execute(&self.0.json_command()).await?.stdout;
        parse_json_lines(&stdout)?
            .pop()
            .ok_or_else(|| DockerError::Docker("docker system df --verbose printed nothing".into()))
    }

    pub fn retry(self, max_retries: u32) -> Self {
        Self(self.0.retry(max_retries))
    }

    pub fn cancel_with(self, token: tokio_util::sync::CancellationToken) -> Self {
        Self(self.0.cancel_with(token))
    }
}

impl crate::exec::script::IntoCommand for DockerSystemDfVerboseBuilder<'_> {
    fn build_str(&self) -> String {
        self.print()
    }
}
