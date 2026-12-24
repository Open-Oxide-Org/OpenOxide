use crate::docker::{DockerCli, core::ArgBuilder, macros::impl_prune_builder, query::filter::ImageFilter};

pub struct DockerImagePruneBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    until: Option<String>,
}

impl<'a> DockerImagePruneBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["image", "prune", "--force"]),
            until: None,
        }
    }
    pub fn filter(mut self, f: ImageFilter) -> Self {
        self.args.filter(f);
        self
    }
    /// Remove every unused image, not only dangling ones.
    pub fn all(mut self, enabled: bool) -> Self {
        self.args.flag_if("--all", enabled);
        self
    }
}
impl_prune_builder!(DockerImagePruneBuilder, until);
