use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerOutput, DockerResult, core::ArgBuilder};

pub struct ComposeConfigBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> ComposeConfigBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["compose", "config"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }

    pub async fn run_json(mut self) -> DockerResult<serde_json::Value> {
        self.args.pair("--format", "json");
        let output = self.cli.execute(&self.args).await?;
        let json = crate::docker::decode(&output.stdout)
            .map_err(|e| crate::exec::ExecError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
        Ok(json)
    }
}

crate::impl_cli_builder_opts!(ComposeConfigBuilder);

docker_cmd! {
    impl ComposeConfigBuilder {
        text hash = "--hash";
        flag no_interpolate = "--no-interpolate";
        flag no_env_resolution = "--no-env-resolution";
        flag quiet = "--quiet";
        flag services = "--services";
        flag volumes = "--volumes";
        compose_scope;
    }
}

impl crate::exec::script::IntoCommand for ComposeConfigBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}
