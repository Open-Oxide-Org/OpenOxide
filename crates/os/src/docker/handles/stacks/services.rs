use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct StackServicesBuilder(stack_name) = ["stack", "services"], cli, [run, into_command] {
        value format = "--format";
    }
}
