use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct ServiceRemoveBuilder(name) = ["service", "rm"], api, [run, into_command] {}
}
