use crate::docker::{DockerCli, core::ArgBuilder, macros::impl_prune_builder, query::filter::ContainerFilter};

pub struct DockerContainerPruneBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    until: Option<String>,
}

impl<'a> DockerContainerPruneBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["container", "prune", "--force"]),
            until: None,
        }
    }
    pub fn filter(mut self, f: ContainerFilter) -> Self {
        self.args.filter(f);
        self
    }
}
impl_prune_builder!(DockerContainerPruneBuilder, until);
