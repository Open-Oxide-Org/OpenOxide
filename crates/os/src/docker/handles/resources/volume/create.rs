use crate::docker::macros::docker_cmd;
use crate::docker::{DockerCli, DockerResult, VolumeDriver, core::ArgBuilder};

pub struct VolumeCreate<'a> {
    pub(crate) cli: &'a DockerCli,
    pub(crate) name: String,
    pub(crate) args: ArgBuilder,
}

impl<'a> VolumeCreate<'a> {
    pub(crate) fn new(cli: &'a DockerCli, name: impl Into<String>) -> Self {
        Self {
            cli,
            name: name.into(),
            args: ArgBuilder::default(),
        }
    }
    pub fn print(&self) -> String {
        let mut a = ArgBuilder::cmd(&["volume", "create"]);
        a.push_all(self.args.clone().build());
        a.push(&self.name);
        a.preview()
    }
    pub async fn run(self) -> DockerResult<String> {
        let mut a = ArgBuilder::cmd(&["volume", "create"]);
        a.inherit_meta(&self.args);
        a.push_all(self.args.build());
        a.push(&self.name);
        Ok(self.cli.execute(&a).await?.stdout.trim().to_string())
    }
}
crate::impl_builder_opts!(VolumeCreate);

docker_cmd! {
    impl VolumeCreate {
        as_str driver(VolumeDriver) = "--driver";
        label label;
        kv opt = "--opt";
    }
}
