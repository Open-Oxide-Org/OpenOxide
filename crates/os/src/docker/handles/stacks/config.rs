use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct StackConfigBuilder() = ["stack", "config"], cli, [run, into_command] {
        value compose_file = "--compose-file";
    }
}
