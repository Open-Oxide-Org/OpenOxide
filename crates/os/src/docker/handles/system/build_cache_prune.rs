use crate::docker::{DockerCli, core::ArgBuilder, macros::impl_prune_builder};

pub struct DockerBuildCachePruneBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    until: Option<String>,
}

impl<'a> DockerBuildCachePruneBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["builder", "prune", "--force"]),
            until: None,
        }
    }

    /// Remove all unused build cache, not only dangling entries.
    pub fn all(mut self, enabled: bool) -> Self {
        self.args.flag_if("--all", enabled);
        self
    }
}

impl_prune_builder!(DockerBuildCachePruneBuilder, until);
