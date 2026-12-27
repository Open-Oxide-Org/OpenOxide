use crate::docker::{macros::docker_cmd, query::filter::TaskFilter};

docker_cmd! {
    pub struct NodePsBuilder(node_id) = ["node", "ps"], api, [run, json(crate::docker::TaskSummary)] {
        filter filter(TaskFilter);
        filters filters(TaskFilter);
    }
}
