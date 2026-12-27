use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct StackRemoveBuilder(stack_name) = ["stack", "rm"], cli, [run, into_command] {}
}
