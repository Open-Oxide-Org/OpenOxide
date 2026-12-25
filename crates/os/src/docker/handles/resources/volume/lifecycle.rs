use crate::docker::{
    DockerCli, DockerOutput, DockerResult, core::ArgBuilder, macros::impl_prune_builder, query::filter::VolumeFilter,
};

pub struct DockerVolumePruneBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
}

impl<'a> DockerVolumePruneBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["volume", "prune", "--force"]),
        }
    }
    pub fn filter(mut self, f: VolumeFilter) -> Self {
        self.args.filter(f);
        self
    }
    /// Also remove unused *named* volumes (Docker 23+). Off by default: only anonymous ones go.
    pub fn all(mut self, enabled: bool) -> Self {
        self.args.flag_if("--all", enabled);
        self
    }
}
impl_prune_builder!(DockerVolumePruneBuilder);

pub struct VolumeRmBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) name: String,
    pub(crate) args: ArgBuilder,
}

impl<'a> VolumeRmBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, name: impl Into<String>) -> Self {
        Self {
            cli,
            name: name.into(),
            args: ArgBuilder::cmd(&["volume", "rm"]),
        }
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        let mut a = self.args;
        a.push(&self.name);
        self.cli.execute(&a).await
    }
}
crate::impl_builder_opts!(VolumeRmBuilder);
