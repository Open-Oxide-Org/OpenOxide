use crate::docker::{macros::docker_cmd, query::filter::ServiceFilter};

docker_cmd! {
    pub struct ServiceListBuilder() = ["service", "ls"], api, [run, into_command, json(crate::docker::ServiceSummary)] {
        filter filter(ServiceFilter);
        filters filters(ServiceFilter);
    }
}
