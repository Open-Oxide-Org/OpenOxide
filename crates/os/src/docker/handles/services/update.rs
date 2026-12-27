use super::specs::{MountTarget, PayloadMount, PayloadName, PublishedPort, ServiceMount, SpreadPreference};
use crate::docker::{core::Protocol, macros::docker_cmd};

/// `--update-order` / `--rollback-order`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateOrder {
    StopFirst,
    StartFirst,
}

impl UpdateOrder {
    fn as_str(self) -> &'static str {
        match self {
            Self::StopFirst => "stop-first",
            Self::StartFirst => "start-first",
        }
    }
}

/// `--update-failure-action`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureAction {
    Pause,
    Continue,
    Rollback,
}

impl FailureAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Continue => "continue",
            Self::Rollback => "rollback",
        }
    }
}

docker_cmd! {
    pub struct ServiceUpdateBuilder(name) = ["service", "update"], api, [run, argv, into_command] {
        value image = "--image";
        display replicas(u32) = "--replicas";
        flag force = "--force";
        kv label_add = "--label-add";
        value label_rm = "--label-rm";
        kv env_add = "--env-add";
        value env_rm = "--env-rm";
        value limit_memory = "--limit-memory";
        display update_parallelism(u32) = "--update-parallelism";
        value update_delay = "--update-delay";
        as_str update_order(UpdateOrder) = "--update-order";
        as_str update_failure_action(FailureAction) = "--update-failure-action";
        as_str rollback_order(UpdateOrder) = "--rollback-order";
        display rollback_parallelism(u32) = "--rollback-parallelism";
        value rollback_delay = "--rollback-delay";
        value network_add = "--network-add";
        value network_rm = "--network-rm";
        value constraint_add = "--constraint-add";
        value constraint_rm = "--constraint-rm";
        value limit_cpu = "--limit-cpu";
        value reserve_cpu = "--reserve-cpu";
        value reserve_memory = "--reserve-memory";
        value health_cmd = "--health-cmd";
        value health_interval = "--health-interval";
        value health_timeout = "--health-timeout";
        display health_retries(u32) = "--health-retries";
        value health_start_period = "--health-start-period";
        /// Forward the control node's registry credentials so workers can pull the image.
        flag with_registry_auth = "--with-registry-auth";
        /// Return once the update is accepted instead of waiting for convergence.
        flag detach = "--detach";
    }
}

impl ServiceUpdateBuilder<'_> {
    pub fn publish_add(mut self, port: PublishedPort) -> Self {
        self.args.pair("--publish-add", port.value());
        self
    }
    /// Docker identifies the port to remove by its container side.
    pub fn publish_rm(mut self, target: u16, protocol: Protocol) -> Self {
        self.args.pair("--publish-rm", format!("{target}/{protocol}"));
        self
    }
    pub fn mount_add(mut self, mount: ServiceMount) -> Self {
        self.args.pair("--mount-add", mount.value());
        self
    }
    pub fn mount_rm(mut self, target: &MountTarget) -> Self {
        self.args.pair("--mount-rm", target.as_str());
        self
    }
    pub fn config_add(mut self, config: PayloadMount) -> Self {
        self.args.pair("--config-add", config.value());
        self
    }
    pub fn config_rm(mut self, name: &PayloadName) -> Self {
        self.args.pair("--config-rm", name.as_str());
        self
    }
    pub fn secret_add(mut self, secret: PayloadMount) -> Self {
        self.args.pair("--secret-add", secret.value());
        self
    }
    pub fn secret_rm(mut self, name: &PayloadName) -> Self {
        self.args.pair("--secret-rm", name.as_str());
        self
    }
    pub fn placement_pref_add(mut self, preference: &SpreadPreference) -> Self {
        self.args.pair("--placement-pref-add", preference.value());
        self
    }
    pub fn placement_pref_rm(mut self, preference: &SpreadPreference) -> Self {
        self.args.pair("--placement-pref-rm", preference.value());
        self
    }
}

// Scale
docker_cmd! {
    pub struct ServiceScaleBuilder() = ["service", "scale"], api, [run, into_command] {
        /// Returns once the new replica count is accepted instead of waiting for convergence.
        flag detach = "--detach";
    }
}

impl ServiceScaleBuilder<'_> {
    pub fn service(mut self, name: impl AsRef<str>, replicas: u32) -> Self {
        self.args.push(format!("{}={}", name.as_ref(), replicas));
        self
    }
}

// Rollback
docker_cmd! {
    pub struct ServiceRollbackBuilder(name) = ["service", "rollback"], api, [run, into_command] {
        /// Return once the rollback is accepted instead of waiting for convergence.
        flag detach = "--detach";
    }
}
