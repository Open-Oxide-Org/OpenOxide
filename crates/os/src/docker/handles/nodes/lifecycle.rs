use crate::docker::macros::docker_cmd;

// Promote
docker_cmd! {
    pub struct NodePromoteBuilder(node_id) = ["node", "promote"], api, [run] {}
}

// Demote
docker_cmd! {
    pub struct NodeDemoteBuilder(node_id) = ["node", "demote"], api, [run] {}
}

// Remove
docker_cmd! {
    pub struct NodeRemoveBuilder(node_id) = ["node", "rm"], api, [run, print, into_command] {
        flag force = "--force";
    }
}
