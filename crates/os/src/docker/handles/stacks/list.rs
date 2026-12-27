use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct StackListBuilder() = ["stack", "ls"], cli, [run, into_command, json(crate::docker::StackSummary)] {}
}
