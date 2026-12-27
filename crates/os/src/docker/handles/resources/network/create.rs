use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerResult, NetworkDriver, NetworkScope, core::ArgBuilder};

pub struct NetworkCreate<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) name: String,
    pub(crate) args: ArgBuilder,
}

impl<'a> NetworkCreate<'a> {
    pub(crate) fn new(cli: &'a DockerCli, name: impl Into<String>) -> Self {
        Self {
            cli,
            name: name.into(),
            args: ArgBuilder::default(),
        }
    }
    pub fn print(&self) -> String {
        let mut a = ArgBuilder::cmd(&["network", "create"]);
        a.push_all(self.args.clone().build());
        a.push(&self.name);
        a.preview()
    }
    pub async fn run(self) -> DockerResult<String> {
        let mut a = ArgBuilder::cmd(&["network", "create"]);
        a.inherit_meta(&self.args);
        a.push_all(self.args.build());
        a.push(&self.name);
        Ok(self.cli.execute(&a).await?.stdout.trim().to_string())
    }
}
crate::impl_builder_opts!(NetworkCreate);

docker_cmd! {
    impl NetworkCreate {
        as_str driver(NetworkDriver) = "--driver";
        text subnet = "--subnet";
        text gateway = "--gateway";
        label label;
        kv opt = "--opt";
        flag attachable = "--attachable";
        flag internal = "--internal";
        flag ipv6 = "--ipv6";
        display scope(NetworkScope) = "--scope";
    }
}

impl crate::exec::script::IntoCommand for NetworkCreate<'_> {
    fn build_str(&self) -> String {
        self.print()
    }
}
