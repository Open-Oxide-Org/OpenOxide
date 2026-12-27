use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct SwarmLeaveBuilder() = ["swarm", "leave"], api, [run, print, into_command] {
        flag force = "--force";
    }
}
