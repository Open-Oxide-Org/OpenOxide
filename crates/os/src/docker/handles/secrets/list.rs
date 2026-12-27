use crate::docker::{macros::docker_cmd, query::filter::SecretFilter};

docker_cmd! {
    pub struct SecretListBuilder() = ["secret", "ls"], api, [run, json(crate::docker::SecretSummary)] {
        filter filter(SecretFilter);
        filters filters(SecretFilter);
    }
}
