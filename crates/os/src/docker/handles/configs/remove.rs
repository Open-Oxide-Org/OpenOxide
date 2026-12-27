use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct ConfigRemoveBuilder(name) = ["config", "rm"], api, [run] {}
}
