use crate::docker::{macros::docker_cmd, query::filter::TaskFilter};

docker_cmd! {
    pub struct ServicePsBuilder(name) = ["service", "ps"], api, [run, into_command, json(crate::docker::TaskSummary)] {
        filter filter(TaskFilter);
        filters filters(TaskFilter);
        /// Full task errors and IDs instead of the table's truncated cells.
        flag no_trunc = "--no-trunc";
        value format = "--format";
    }
}
