use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerOutput, DockerResult, core::ArgBuilder};

/// `docker compose` with a caller-chosen subcommand and flags, kept to one project and file.
pub struct ComposeCustomBuilder<'a> {
    cli: &'a DockerCli,
    args: ArgBuilder,
}

impl<'a> ComposeCustomBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, words: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut args = ArgBuilder::cmd(&["compose"]);
        args.push_all(words.into_iter().map(Into::into));
        Self { cli, args }
    }

    pub fn argv(&self) -> Vec<String> {
        self.args.clone().build()
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }
}

docker_cmd! {
    impl ComposeCustomBuilder {
        global file = "--file";
        global env_file = "--env-file";
        global project = "--project-name";
    }
}
