use crate::docker::macros::docker_cmd;

docker_cmd! {
    pub struct SwarmUpdateBuilder() = ["swarm", "update"], api, [run] {
        display task_history_limit(u32) = "--task-history-limit";
        value cert_expiry = "--cert-expiry";
        display snapshot_interval(u32) = "--snapshot-interval";
        value dispatcher_heartbeat = "--dispatcher-heartbeat";
    }
}

impl SwarmUpdateBuilder<'_> {
    pub fn autolock(mut self, lock: bool) -> Self {
        self.args.flag(&format!("--autolock={lock}"));
        self
    }
}
