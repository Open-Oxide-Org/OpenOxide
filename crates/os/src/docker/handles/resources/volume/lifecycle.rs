use crate::docker::{
    DockerCli,
    core::ArgBuilder,
    macros::{docker_cmd, impl_prune_builder},
    query::filter::VolumeFilter,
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

docker_cmd! {
    pub struct VolumeRmBuilder(name) = ["volume", "rm"], api, [run] {}
}
