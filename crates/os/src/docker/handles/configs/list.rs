use crate::docker::{macros::docker_cmd, query::filter::ConfigFilter};

docker_cmd! {
    pub struct ConfigListBuilder() = ["config", "ls"], api, [run, json(crate::docker::ConfigSummary)] {
        filter filter(ConfigFilter);
        filters filters(ConfigFilter);
    }
}
