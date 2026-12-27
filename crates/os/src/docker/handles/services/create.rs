use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct ServiceCreateBuilder(image) = ["service", "create"], api, [run, into_command] {
        value name = "--name";
        display replicas(u32) = "--replicas";
        kv env = "--env";
    }
}
