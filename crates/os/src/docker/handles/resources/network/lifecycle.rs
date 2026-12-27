use crate::docker::{
    DockerCli,
    core::ArgBuilder,
    macros::{docker_cmd, impl_prune_builder},
    query::filter::NetworkFilter,
};

pub struct DockerNetworkPruneBuilder<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) args: ArgBuilder,
    until: Option<String>,
}

impl<'a> DockerNetworkPruneBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["network", "prune", "--force"]),
            until: None,
        }
    }
    pub fn filter(mut self, f: NetworkFilter) -> Self {
        self.args.filter(f);
        self
    }
}
impl_prune_builder!(DockerNetworkPruneBuilder, until);

docker_cmd! {
    pub struct NetworkRmBuilder(name) = ["network", "rm"], api, [run] {}
}

docker_cmd! {
    pub struct NetworkConnectBuilder(network, container) = ["network", "connect"], api, [run, into_command] {}
}

docker_cmd! {
    pub struct NetworkDisconnectBuilder(network, container) = ["network", "disconnect"], api, [run] {}
}
