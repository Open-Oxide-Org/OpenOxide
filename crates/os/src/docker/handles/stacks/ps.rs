use crate::docker::{macros::docker_cmd, query::filter::TaskFilter};

docker_cmd! {
    pub struct StackPsBuilder(stack_name) = ["stack", "ps"], cli, [run, into_command, json(crate::docker::TaskSummary)] {
        filter filter(TaskFilter);
        filters filters(TaskFilter);
    }
}
