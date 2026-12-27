use crate::docker::{
    core::types::{NodeAvailability, NodeRole},
    macros::docker_cmd,
};

docker_cmd! {
    pub struct NodeUpdateBuilder(node_id) = ["node", "update"], api, [run, print, into_command] {
        display availability(NodeAvailability) = "--availability";
        display role(NodeRole) = "--role";
        kv label = "--label-add";
        value remove_label = "--label-rm";
    }
}
