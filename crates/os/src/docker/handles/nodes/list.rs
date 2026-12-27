use crate::docker::{macros::docker_cmd, query::filter::NodeFilter};

docker_cmd! {
    pub struct NodeListBuilder() = ["node", "ls"], api, [run, json(crate::docker::NodeSummary)] {
        filter filter(NodeFilter);
        filters filters(NodeFilter);
    }
}
