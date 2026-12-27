use crate::docker::macros::docker_cmd;
use crate::docker::{
    BuildProgress, DockerCli, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent,
    core::{ArgBuilder, Platform},
};
use std::path::Path;
use tokio::sync::mpsc;

pub struct BuildBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) context: String,
    pub(crate) args: ArgBuilder,
}

impl<'a> BuildBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, context: impl AsRef<Path>) -> Self {
        Self {
            cli,
            context: context.as_ref().to_string_lossy().into_owned(),
            args: ArgBuilder::default(),
        }
    }
    pub fn dockerfile(mut self, v: impl AsRef<Path>) -> Self {
        self.args.pair("--file", v.as_ref().to_string_lossy());
        self
    }
    pub fn progress(mut self, v: impl Into<BuildProgress>) -> Self {
        let p: BuildProgress = v.into();
        self.args.pair("--progress", p.as_str());
        self
    }

    pub fn print(&self) -> String {
        let mut a = ArgBuilder::cmd(&["image", "build"]);
        a.push_all(self.args.clone().build());
        a.push(&self.context);
        a.preview()
    }

    pub async fn build(self) -> DockerResult<DockerOutput> {
        let mut a = ArgBuilder::cmd(&["image", "build"]);
        a.inherit_meta(&self.args);
        a.push_all(self.args.build());
        a.push(&self.context);
        self.cli.execute(&a).await
    }

    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        let mut a = ArgBuilder::cmd(&["image", "build"]);
        a.inherit_meta(&self.args);
        a.push_all(self.args.build());
        a.push(&self.context);
        self.cli.execute_stream(&a, sender).await
    }
}
crate::impl_builder_opts!(BuildBuilder);

docker_cmd! {
    impl BuildBuilder {
        text tag = "--tag";
        text target = "--target";
        kv build_arg = "--build-arg";
        text cache_from = "--cache-from";
        text cache_to = "--cache-to";
        text secret = "--secret";
        text ssh = "--ssh";
        flag no_cache = "--no-cache";
        flag pull = "--pull";
        display platform(Platform) = "--platform";
        label label;
    }
}

impl crate::exec::script::IntoCommand for BuildBuilder<'_> {
    fn build_str(&self) -> String {
        let mut a = ArgBuilder::cmd(&["image", "build"]);
        a.push_all(self.args.clone().build());
        a.push(&self.context);
        a.preview()
    }
}
