use super::filter::ServiceFilter;
use crate::docker::{DockerCli, DockerOutput, DockerResult, ServiceSummary};

// ── ServiceQuery ──────────────────────────────────────────────────────────────

/// Fluent builder for `docker service ls`.
pub struct ServiceQuery<'a> {
    cli: &'a DockerCli,
    filters: Vec<ServiceFilter>,
}

impl<'a> ServiceQuery<'a> {
    pub(super) fn new(cli: &'a DockerCli) -> Self {
        Self { cli, filters: vec![] }
    }

    pub fn filter(mut self, f: ServiceFilter) -> Self {
        self.filters.push(f);
        self
    }
    pub fn filters(mut self, fs: impl IntoIterator<Item = ServiceFilter>) -> Self {
        self.filters.extend(fs);
        self
    }

    fn args(&self) -> Vec<String> {
        let mut a = vec!["service".into(), "ls".into(), "--format".into(), "{{json .}}".into()];
        for f in &self.filters {
            a.extend(["--filter".into(), f.to_string()]);
        }
        a
    }

    pub async fn list(self) -> DockerResult<Vec<ServiceSummary>> {
        let args = self.args();
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.cli.json_lines(&refs).await
    }

    pub async fn exists(self) -> DockerResult<bool> {
        Ok(!self.list().await?.is_empty())
    }
}

// ── ServiceUpdate ─────────────────────────────────────────────────────────────

#[derive(bon::Builder)]
#[builder(
    builder_type(name = ServiceUpdate, vis = "pub", doc {
        /// Fluent builder for `docker service update`.
        ///
        /// Terminal method: [`.run()`].
    }),
    start_fn(name = builder, vis = ""),
    finish_fn(name = finish, vis = "")
)]
struct ServiceUpdateSpec<'a> {
    #[builder(start_fn)]
    cli: &'a DockerCli,
    #[builder(start_fn)]
    name: String,
    #[builder(field)]
    label_add: Vec<(String, String)>,
    #[builder(field)]
    label_rm: Vec<String>,
    #[builder(field)]
    env_add: Vec<(String, String)>,
    #[builder(field)]
    env_rm: Vec<String>,
    #[builder(field)]
    constraint_add: Vec<String>,
    #[builder(field)]
    constraint_rm: Vec<String>,
    #[builder(field)]
    rollback: bool,
    #[builder(field)]
    force: bool,
    #[builder(field)]
    extra: Vec<String>,
    #[builder(into)]
    image: Option<String>,
    #[builder(into)]
    limit_memory: Option<String>,
    #[builder(into)]
    limit_cpu: Option<String>,
    #[builder(into)]
    reserve_memory: Option<String>,
    #[builder(into)]
    reserve_cpu: Option<String>,
    #[builder(into)]
    update_delay: Option<String>,
    replicas: Option<u32>,
    update_parallelism: Option<u32>,
}

impl<'a> ServiceUpdate<'a> {
    pub(super) fn new(cli: &'a DockerCli, name: impl Into<String>) -> Self {
        ServiceUpdateSpec::builder(cli, name.into())
    }
}

impl<'a, S: service_update::State> ServiceUpdate<'a, S> {
    pub fn label_add(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.label_add.push((k.into(), v.into()));
        self
    }
    pub fn label_rm(mut self, k: impl Into<String>) -> Self {
        self.label_rm.push(k.into());
        self
    }

    pub fn env_add(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.env_add.push((k.into(), v.into()));
        self
    }
    pub fn env_rm(mut self, k: impl Into<String>) -> Self {
        self.env_rm.push(k.into());
        self
    }

    pub fn constraint_add(mut self, c: impl Into<String>) -> Self {
        self.constraint_add.push(c.into());
        self
    }
    pub fn constraint_rm(mut self, c: impl Into<String>) -> Self {
        self.constraint_rm.push(c.into());
        self
    }

    /// Apply `--rollback` to revert the service to the previous spec.
    pub fn rollback(mut self) -> Self {
        self.rollback = true;
        self
    }
    /// Force an update even if nothing changed.
    pub fn force(mut self) -> Self {
        self.force = true;
        self
    }
}

impl<'a, S: service_update::IsComplete> ServiceUpdate<'a, S> {
    #[cfg(test)]
    fn build_args(self) -> Vec<String> {
        self.finish().build_args()
    }

    pub fn print(self) -> String {
        self.finish().build_args().join(" ")
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.finish().run().await
    }
}

impl ServiceUpdateSpec<'_> {
    fn build_args(&self) -> Vec<String> {
        let mut a = vec!["service".to_string(), "update".to_string()];

        if let Some(v) = &self.image {
            a.extend(["--image".into(), v.clone()]);
        }
        if let Some(n) = self.replicas {
            a.extend(["--replicas".into(), n.to_string()]);
        }

        for (k, v) in &self.label_add {
            a.extend(["--label-add".into(), format!("{k}={v}")]);
        }
        for k in &self.label_rm {
            a.extend(["--label-rm".into(), k.clone()]);
        }
        for (k, v) in &self.env_add {
            a.extend(["--env-add".into(), format!("{k}={v}")]);
        }
        for k in &self.env_rm {
            a.extend(["--env-rm".into(), k.clone()]);
        }
        for c in &self.constraint_add {
            a.extend(["--constraint-add".into(), c.clone()]);
        }
        for c in &self.constraint_rm {
            a.extend(["--constraint-rm".into(), c.clone()]);
        }

        if let Some(v) = &self.limit_memory {
            a.extend(["--limit-memory".into(), v.clone()]);
        }
        if let Some(v) = &self.limit_cpu {
            a.extend(["--limit-cpu".into(), v.clone()]);
        }
        if let Some(v) = &self.reserve_memory {
            a.extend(["--reserve-memory".into(), v.clone()]);
        }
        if let Some(v) = &self.reserve_cpu {
            a.extend(["--reserve-cpu".into(), v.clone()]);
        }

        if let Some(n) = self.update_parallelism {
            a.extend(["--update-parallelism".into(), n.to_string()]);
        }
        if let Some(v) = &self.update_delay {
            a.extend(["--update-delay".into(), v.clone()]);
        }

        if self.rollback {
            a.push("--rollback".into());
        }
        if self.force {
            a.push("--force".into());
        }

        a.extend(self.extra.clone());
        a.push(self.name.clone());
        a
    }
    pub async fn run(self) -> DockerResult<DockerOutput> {
        let args = self.build_args();
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.cli.run(refs).await
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
#[path = "service_test.rs"]
mod tests;
