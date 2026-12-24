use crate::docker::{
    DockerCli, DockerDiskUsage, DockerError, DockerResult, core::ArgBuilder, macros::shell_preview,
    parse_disk_usage_json, parse_disk_usage_table,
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
