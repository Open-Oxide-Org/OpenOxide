use crate::docker::{
    DockerOutput, DockerResult,
    client::DockerCli,
    core::{ArgBuilder, types::ResolveImage},
};

pub struct StackDeployBuilder<'a> {
    cli: &'a DockerCli,
    args: ArgBuilder,
    stack_name: String,
    env: Vec<(String, String)>,
    stdin: Option<Vec<u8>>,
}

impl<'a> StackDeployBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, stack_name: impl Into<String>) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["stack", "deploy"]),
            stack_name: stack_name.into(),
            env: Vec::new(),
            stdin: None,
        }
    }

    pub fn compose_file(mut self, path: impl AsRef<str>) -> Self {
        self.args.pair("--compose-file", path);
        self
    }
    pub fn compose_bytes(self, content: &[u8]) -> Self {
        self.compose_file("-").stdin(content.to_vec())
    }
    pub fn compose_string(self, content: impl AsRef<str>) -> Self {
        self.compose_file("-").stdin(content.as_ref().as_bytes().to_vec())
    }

    pub fn with_registry_auth(mut self) -> Self {
        self.args.flag("--with-registry-auth");
        self
    }
    pub fn prune(mut self) -> Self {
        self.args.flag("--prune");
        self
    }
    pub fn resolve_image(mut self, resolve: ResolveImage) -> Self {
        self.args.pair("--resolve-image", resolve.to_string());
        self
    }

    /// Further `docker stack deploy` flags, passed as written.
    pub fn flags(mut self, words: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args.push_all(words.into_iter().map(Into::into));
        self
    }
    /// A variable for the compose file's `${NAME}` references. `stack deploy` has no `--env-file`,
    /// so these are set on the `docker` process through `env`.
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn argv(&self) -> Vec<String> {
        let mut a = self.args.clone();
        a.push(&self.stack_name);
        a.build()
    }

    fn stdin(mut self, data: Vec<u8>) -> Self {
        self.stdin = Some(data);
        self
    }

    pub async fn run(mut self) -> DockerResult<DockerOutput> {
        self.args.push(&self.stack_name);
        self.cli
            .execute_process(&self.args, &self.env, self.stdin.as_deref())
            .await
    }
}
crate::impl_cli_builder_opts!(StackDeployBuilder);

impl crate::exec::script::IntoCommand for StackDeployBuilder<'_> {
    fn build_str(&self) -> String {
        let mut a = self.args.clone();
        a.push(&self.stack_name);
        match &self.stdin {
            Some(content) => format!(
                "printf '%s' {} | {}",
                crate::exec::script::shell_single_quote(&String::from_utf8_lossy(content)),
                a.preview()
            ),
            None => a.preview(),
        }
    }
}
