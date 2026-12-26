//! `SwarmSettings` + a service description -> a deterministic compose `3.8` stack file.
//!
//! Output is byte-stable for equal input (declared field order, sorted maps) so redeploying
//! unchanged settings is a `stack deploy` no-op. Secret *values* never reach this module:
//! vault-backed values are referenced as external Docker secrets/configs.

use std::collections::BTreeMap;

use serde::Serialize;

use super::settings::{
    Constraint, ConstraintKey, ConstraintOperator, Context, ModeKind, Platform, SWARM_NETWORK, SettingsError,
    SwarmSettings, TargetNode, UpdateConfig, UpdateOrder, format_duration, is_token,
};

#[derive(Debug, Clone)]
pub enum Mount {
    Bind {
        source: String,
        target: String,
        read_only: bool,
    },
    Volume {
        name: String,
        target: String,
        read_only: bool,
    },
    /// A config-file mount, delivered as a Docker config so it exists on every node.
    Config { docker_name: String, target: String },
}

impl Mount {
    pub fn is_node_local(&self) -> bool {
        !matches!(self, Self::Config { .. })
    }
}

/// An external Docker secret exposed at `/run/secrets/{name}`.
#[derive(Debug, Clone)]
pub struct SecretRef {
    pub name: String,
    pub docker_name: String,
}

#[derive(Debug, Clone)]
pub struct RenderInput<'a> {
    pub service_id: i64,
    pub image: &'a str,
    /// `sha256:<64 hex>`; pins the image when known.
    pub image_digest: Option<&'a str>,
    pub replicas: u64,
    pub command: Vec<String>,
    /// Non-secret variables only.
    pub environment: BTreeMap<String, String>,
    pub secrets: Vec<SecretRef>,
    pub mounts: Vec<Mount>,
    /// Node used for data-locality pinning when settings carry none.
    pub first_deploy_node: Option<&'a str>,
    pub context: Context,
}

/// What a plan adds to a [`RenderInput`]; the default changes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderOverrides {
    /// Every task runs on this node, in place of the `first_deploy_node` pin.
    pub target_node: Option<TargetNode>,
    /// Replaces the image's entrypoint; empty keeps it.
    pub entrypoint: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub yaml: String,
    pub warnings: Vec<String>,
}

pub fn stack_name(service_id: i64) -> String {
    format!("openoxide-svc-{service_id}")
}

pub fn render(input: &RenderInput, settings: &SwarmSettings) -> Result<Rendered, Vec<SettingsError>> {
    render_with(input, settings, &RenderOverrides::default())
}

pub fn render_with(
    input: &RenderInput,
    settings: &SwarmSettings,
    overrides: &RenderOverrides,
) -> Result<Rendered, Vec<SettingsError>> {
    settings.validate(&input.context)?;
    let image = pinned_image(input.image, input.image_digest).map_err(|message| {
        vec![SettingsError {
            field: "image".into(),
            message,
        }]
    })?;

    let kind = settings.mode_kind();
    let mut warnings = Vec::new();

    let (mode, replicas) = match kind {
        ModeKind::Replicated => ("replicated", settings.effective_replicas(input.replicas)),
        ModeKind::Global => ("global", None),
        ModeKind::ReplicatedJob => {
            check_job_counts(settings)?;
            ("replicated-job", Some(settings.job_completions()))
        }
        ModeKind::GlobalJob => ("global-job", None),
    };
    let has_local_mounts = input.mounts.iter().any(Mount::is_node_local);
    let keeps_local_data = input.context.is_database || has_local_mounts;
    let placement = placement(input, settings, overrides.target_node.as_ref())?;
    if has_local_mounts && placement.pinned {
        warnings.push(
            "Volumes and bind mounts are node-local: the service is pinned to one node so its data stays reachable."
                .into(),
        );
    }

    let restart = if kind.is_job() {
        Some(RestartOut {
            condition: Some("none".into()),
            ..RestartOut::default()
        })
    } else {
        settings.restart_policy.as_ref().map(restart_out)
    };

    let mut networks = BTreeMap::new();
    let mut top_networks = BTreeMap::new();
    if !settings.detach_default_network {
        networks.insert(
            SWARM_NETWORK.to_owned(),
            NetworkOut {
                aliases: vec![stack_name(input.service_id)],
            },
        );
        top_networks.insert(
            SWARM_NETWORK.to_owned(),
            ExternalNetwork {
                external: true,
                name: SWARM_NETWORK.into(),
            },
        );
    }
    for network in settings.networks.iter().flatten() {
        let aliases: Vec<String> = sorted(network.aliases.clone());
        networks.insert(network.target.clone(), NetworkOut { aliases });
        top_networks.insert(
            network.target.clone(),
            ExternalNetwork {
                external: true,
                name: network.target.clone(),
            },
        );
        if !network.driver_opts.is_empty() {
            warnings.push(format!(
                "Driver options for network `{}` are ignored: a stack file cannot set them.",
                network.target
            ));
        }
    }

    let mut volumes = Vec::new();
    let mut configs = Vec::new();
    let mut top_configs = BTreeMap::new();
    let mut top_volumes = BTreeMap::new();
    for mount in &input.mounts {
        match mount {
            Mount::Bind {
                source,
                target,
                read_only,
            } => volumes.push(VolumeOut {
                kind: "bind",
                source: source.clone(),
                target: target.clone(),
                read_only: *read_only,
            }),
            Mount::Volume {
                name,
                target,
                read_only,
            } => {
                // `stack deploy` rejects an undeclared named volume. Pinning `name` keeps the
                // exact Docker volume (created on first use) instead of a stack-prefixed one.
                top_volumes.insert(name.clone(), NamedVolume { name: name.clone() });
                volumes.push(VolumeOut {
                    kind: "volume",
                    source: name.clone(),
                    target: target.clone(),
                    read_only: *read_only,
                });
            }
            Mount::Config { docker_name, target } => {
                configs.push(ConfigOut {
                    source: docker_name.clone(),
                    target: target.clone(),
                });
                top_configs.insert(
                    docker_name.clone(),
                    ExternalRef {
                        external: true,
                        name: docker_name.clone(),
                    },
                );
            }
        }
    }
    configs.sort_by(|a, b| a.source.cmp(&b.source));

    let mut secrets: Vec<&SecretRef> = input.secrets.iter().collect();
    secrets.sort_by(|a, b| a.name.cmp(&b.name));
    let secret_names: Vec<&str> = secrets.iter().map(|secret| secret.name.as_str()).collect();
    let top_secrets: BTreeMap<String, ExternalRef> = secrets
        .iter()
        .map(|secret| {
            (
                secret.docker_name.clone(),
                ExternalRef {
                    external: true,
                    name: secret.docker_name.clone(),
                },
            )
        })
        .collect();

    // Defensive: a name delivered as a secret must never also appear as plaintext.
    let environment = input
        .environment
        .iter()
        .filter(|(key, _)| !secret_names.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), escape(value)))
        .collect();

    let endpoint = settings.endpoint_spec.as_ref();
    let ports = if kind.is_job() {
        Vec::new()
    } else {
        endpoint
            .map(|spec| {
                spec.ports
                    .iter()
                    .map(|port| PortOut {
                        target: port.target_port,
                        published: port.published_port,
                        protocol: port.protocol().to_owned(),
                        mode: port.publish_mode().to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let labels = settings.labels.as_ref().map(|labels| {
        labels
            .iter()
            .map(|(key, value)| (key.clone(), escape(value)))
            .collect::<BTreeMap<_, _>>()
    });

    // The old task holds the node's port until it stops, so a new one started first never gets it.
    let single_node = placement.names_one_node();
    let holds_host_port = single_node && ports.iter().any(|port| port.mode == "host" && port.published.is_some());
    let update_defaults = UpdateConfig::update_default(keeps_local_data || holds_host_port);
    let rollback_defaults = UpdateConfig::rollback_default(keeps_local_data || holds_host_port);
    let starts_first = [&settings.update_config, &settings.rollback_config]
        .into_iter()
        .flatten()
        .any(|config| config.order.as_deref() == Some(UpdateOrder::StartFirst.as_str()));
    if holds_host_port && starts_first {
        warnings.push(
            "start-first cannot work with a host-mode published port on a single node: the new task waits for a port the old one still holds. Use stop-first or ingress mode."
                .into(),
        );
    } else if holds_host_port && !keeps_local_data && settings.update_config.is_none() {
        warnings.push(
            "A host-mode published port on a single node cannot start the new task first: updates stop the old task first."
                .into(),
        );
    }

    let service = ServiceOut {
        image,
        entrypoint: overrides.entrypoint.iter().map(|part| escape(part)).collect(),
        command: input.command.iter().map(|part| escape(part)).collect(),
        environment,
        labels: BTreeMap::from([("openoxide.service_id".to_owned(), input.service_id.to_string())]),
        deploy: DeployOut {
            mode: mode.into(),
            replicas,
            endpoint_mode: endpoint.and_then(|spec| spec.mode.clone()),
            labels,
            placement: placement.into_out(),
            update_config: Some(update_out(settings.update_config.as_ref(), update_defaults)),
            rollback_config: Some(update_out(settings.rollback_config.as_ref(), rollback_defaults)),
            restart_policy: restart,
            resources: settings.resources.as_ref().map(resources_out),
        },
        healthcheck: settings.healthcheck.as_ref().and_then(healthcheck_out),
        logging: settings.log_driver.as_ref().map(|driver| LoggingOut {
            driver: driver.name.clone(),
            options: driver.options.clone(),
        }),
        ulimits: settings
            .ulimits
            .iter()
            .flatten()
            .map(|ulimit| {
                (
                    ulimit.name.clone(),
                    UlimitOut {
                        soft: ulimit.soft,
                        hard: ulimit.hard,
                    },
                )
            })
            .collect(),
        stop_grace_period: settings.stop_grace_period.map(format_duration),
        networks,
        ports,
        volumes,
        configs,
        secrets: secrets
            .iter()
            .map(|secret| SecretOut {
                source: secret.docker_name.clone(),
                target: secret.name.clone(),
            })
            .collect(),
    };

    let compose = Compose {
        version: "3.8",
        services: BTreeMap::from([("app".to_owned(), service)]),
        networks: top_networks,
        volumes: top_volumes,
        configs: top_configs,
        secrets: top_secrets,
    };
    let yaml = serde_yaml_ng::to_string(&compose).map_err(|error| {
        vec![SettingsError {
            field: "render".into(),
            message: error.to_string(),
        }]
    })?;

    Ok(Rendered { yaml, warnings })
}

impl UpdateConfig {
    /// Dokploy's `generateConfigContainer` defaults.
    /// What an unset `update_config` deploys with.
    pub fn update_default(keeps_local_data: bool) -> Self {
        Self {
            failure_action: Some("rollback".into()),
            ..Self::rollback_default(keeps_local_data)
        }
    }

    /// What an unset `rollback_config` deploys with.
    pub fn rollback_default(keeps_local_data: bool) -> Self {
        Self {
            parallelism: Some(1),
            order: Some(UpdateOrder::default_for(keeps_local_data).as_str().into()),
            ..Self::default()
        }
    }
}

/// A stack file has one job count, which Docker uses as both the total and the concurrency.
fn check_job_counts(settings: &SwarmSettings) -> Result<(), Vec<SettingsError>> {
    let job = settings.mode.as_ref().and_then(|mode| mode.replicated_job.as_ref());
    match job.map(|job| (job.max_concurrent, job.total_completions)) {
        Some((Some(concurrent), Some(total))) if concurrent != total => Err(error(
            "mode.ReplicatedJob",
            format!(
                "a stack cannot run {total} completions {concurrent} at a time; set MaxConcurrent and TotalCompletions to the same number"
            ),
        )),
        _ => Ok(()),
    }
}

impl SwarmSettings {
    /// How many tasks of a replicated job have to complete.
    pub fn job_completions(&self) -> u64 {
        self.mode
            .as_ref()
            .and_then(|mode| mode.replicated_job.as_ref())
            .and_then(|job| job.total_completions.or(job.max_concurrent))
            .unwrap_or(1)
    }
}

/// `repo:tag` -> `repo@sha256:...`; keeps registry ports (`host:5000/repo`) intact.
pub fn pinned_image(image: &str, digest: Option<&str>) -> Result<String, String> {
    if image.is_empty() || image.chars().any(char::is_whitespace) {
        return Err("image reference is empty or contains whitespace".into());
    }
    let Some(digest) = digest else {
        return Ok(image.to_owned());
    };
    let valid = digest
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()));
    if !valid {
        return Err(format!("`{digest}` is not a sha256 digest"));
    }
    let name = image.split('@').next().unwrap_or(image);
    let last_slash = name.rfind('/').map_or(0, |index| index + 1);
    let repo = match name[last_slash..].find(':') {
        Some(colon) => &name[..last_slash + colon],
        None => name,
    };
    Ok(format!("{repo}@{digest}"))
}

/// `stack deploy` interpolates `$VAR`; literal dollars must be doubled.
fn escape(value: &str) -> String {
    value.replace('$', "$$")
}

fn sorted(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    values.dedup();
    values
}

struct PlacementParts {
    constraints: Vec<String>,
    preferences: Vec<String>,
    max_replicas: Option<u64>,
    /// Whether the renderer, not the user's constraints, chose the node.
    pinned: bool,
}

/// The user's constraints and platforms, plus the pin that keeps tasks on the target node or
/// next to their data. A pin that could never be satisfied together with them is an error.
fn placement(
    input: &RenderInput,
    settings: &SwarmSettings,
    target: Option<&TargetNode>,
) -> Result<PlacementParts, Vec<SettingsError>> {
    let spec = settings.placement.as_ref();
    let user: Vec<Constraint> = spec
        .iter()
        .flat_map(|spec| &spec.constraints)
        .filter_map(|text| Constraint::parse(text))
        .collect();
    let mut constraints = user.clone();
    constraints.extend(platform_constraints(spec.map_or(&[], |spec| &spec.platforms))?);

    let has_local_mounts = input.mounts.iter().any(Mount::is_node_local);
    // The node whose disk already holds this service's data, if any.
    let data_node = settings
        .pinned_node
        .as_deref()
        .filter(|_| input.context.is_database || has_local_mounts);
    let mut errors = Vec::new();
    let mut pinned = true;

    if let Some(target) = target {
        if !is_token(&target.id) {
            return Err(error("target_node", "the node id is not a plain identifier".into()));
        }
        let name = target.hostname.as_deref().unwrap_or(&target.id);
        for constraint in user.iter().filter(|constraint| target.contradicted_by(constraint)) {
            errors.extend(error(
                "placement.Constraints",
                format!(
                    "`{constraint}` contradicts the target node {name} (`{}`); remove the constraint or choose another server",
                    target.constraint()
                ),
            ));
        }
        constraints.push(target.constraint());
        if let Some(node) = data_node {
            match target.hostname.as_deref() {
                _ if settings.data_node_id().is_some_and(|id| id != target.id) => errors.extend(error(
                    "target_node",
                    format!("this service's data is on {node}, which is a different node from the target {name}; move the data first or choose {node}"),
                )),
                _ if settings.data_node_id().is_some() => {}
                Some(hostname) if hostname.eq_ignore_ascii_case(node) => {}
                Some(hostname) => errors.extend(error(
                    "target_node",
                    format!("this service's data is on {node}, but the target node is {hostname}; move the data first or choose {node}"),
                )),
                // Unverifiable without a hostname, so both stand: a task that stays pending
                // is safer than one that starts on an empty disk.
                None => constraints.push(Constraint::equals(ConstraintKey::NodeHostname, node)),
            }
        }
    } else if user.iter().any(Constraint::chooses_node) {
        pinned = false;
        if let Some(node) = data_node {
            let id = settings.data_node_id();
            for constraint in user.iter().filter(|constraint| {
                constraint.contradicts(&ConstraintKey::NodeHostname, node)
                    || id.is_some_and(|id| constraint.contradicts(&ConstraintKey::NodeId, id))
            }) {
                errors.extend(error(
                    "placement.Constraints",
                    format!("`{constraint}` contradicts `node.hostname == {node}`, where this service's data is"),
                ));
            }
        }
    } else {
        match settings.pinned_node.as_deref().or(input.first_deploy_node) {
            Some(_) if settings.data_node_id().is_some() => {
                constraints.extend(
                    settings
                        .data_node_id()
                        .map(|id| Constraint::equals(ConstraintKey::NodeId, id)),
                );
            }
            Some(node) => constraints.push(Constraint::equals(ConstraintKey::NodeHostname, node)),
            None if has_local_mounts => constraints.push(Constraint::equals(ConstraintKey::NodeRole, "manager")),
            None => pinned = false,
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut rendered: Vec<String> = Vec::new();
    for constraint in constraints.iter().map(ToString::to_string) {
        if !rendered.contains(&constraint) {
            rendered.push(constraint);
        }
    }
    Ok(PlacementParts {
        constraints: rendered,
        preferences: spec
            .iter()
            .flat_map(|spec| &spec.preferences)
            .map(|preference| preference.spread.spread_descriptor.clone())
            .collect(),
        max_replicas: spec.and_then(|spec| spec.max_replicas),
        pinned,
    })
}

fn error(field: &str, message: String) -> Vec<SettingsError> {
    vec![SettingsError {
        field: field.into(),
        message,
    }]
}

/// Stack files have no `platforms` key, so a platform becomes constraints. Constraints are ANDed,
/// which cannot say "either of these".
fn platform_constraints(platforms: &[Platform]) -> Result<Vec<Constraint>, Vec<SettingsError>> {
    let os = platforms.iter().map(|platform| platform.os.to_ascii_lowercase());
    let arch = platforms
        .iter()
        .map(|platform| node_architecture(&platform.architecture));
    let mut constraints = Vec::new();
    for (key, values) in [
        (ConstraintKey::PlatformOs, sorted(os.collect())),
        (ConstraintKey::PlatformArch, sorted(arch.collect())),
    ] {
        match values.as_slice() {
            [] => {}
            [value] => constraints.push(Constraint::equals(key, value)),
            _ => {
                return Err(error(
                    "placement.Platforms",
                    format!(
                        "a stack cannot allow more than one `{}`; keep one platform",
                        key.as_str()
                    ),
                ));
            }
        }
    }
    Ok(constraints)
}

/// Constraints match what the node reports (`uname -m`), not the image platform's name.
fn node_architecture(architecture: &str) -> String {
    match architecture.to_ascii_lowercase().as_str() {
        "amd64" => "x86_64".into(),
        "arm64" => "aarch64".into(),
        other => other.into(),
    }
}

impl PlacementParts {
    fn names_one_node(&self) -> bool {
        self.constraints
            .iter()
            .filter_map(|text| Constraint::parse(text))
            .any(|constraint| {
                matches!(constraint.key, ConstraintKey::NodeId | ConstraintKey::NodeHostname)
                    && constraint.operator == ConstraintOperator::Equals
            })
    }

    fn into_out(self) -> Option<PlacementOut> {
        if self.constraints.is_empty() && self.preferences.is_empty() && self.max_replicas.is_none() {
            return None;
        }
        Some(PlacementOut {
            constraints: self.constraints,
            preferences: self
                .preferences
                .into_iter()
                .map(|spread| PreferenceOut { spread })
                .collect(),
            max_replicas_per_node: self.max_replicas,
        })
    }
}

fn update_out(config: Option<&UpdateConfig>, defaults: UpdateConfig) -> UpdateOut {
    let config = config.unwrap_or(&defaults);
    UpdateOut {
        parallelism: config.parallelism,
        delay: config.delay.map(format_duration),
        failure_action: config.failure_action.clone(),
        monitor: config.monitor.map(format_duration),
        max_failure_ratio: config.max_failure_ratio,
        order: config.order.clone(),
    }
}

fn restart_out(policy: &super::settings::RestartPolicy) -> RestartOut {
    RestartOut {
        condition: policy.condition.clone(),
        delay: policy.delay.map(format_duration),
        max_attempts: policy.max_attempts,
        window: policy.window.map(format_duration),
    }
}

fn resources_out(resources: &super::settings::Resources) -> ResourcesOut {
    let spec = |spec: &super::settings::ResourceSpec| ResourceSpecOut {
        cpus: spec.nano_cpus.map(format_cpus),
        memory: spec.memory_bytes.map(format_bytes),
    };
    ResourcesOut {
        limits: resources.limits.as_ref().map(spec),
        reservations: resources.reservations.as_ref().map(spec),
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "g"), (1 << 20, "m"), (1 << 10, "k")];
    UNITS
        .iter()
        .find(|(size, _)| bytes >= *size && bytes.is_multiple_of(*size))
        .map_or_else(|| format!("{bytes}b"), |(size, unit)| format!("{}{unit}", bytes / size))
}

fn format_cpus(nano: u64) -> String {
    let (whole, frac) = (nano / 1_000_000_000, nano % 1_000_000_000);
    if frac == 0 {
        return whole.to_string();
    }
    format!("{whole}.{}", format!("{frac:09}").trim_end_matches('0'))
}

fn healthcheck_out(check: &super::settings::Healthcheck) -> Option<HealthcheckOut> {
    if check.test.first().is_some_and(|instruction| instruction == "NONE") {
        return Some(HealthcheckOut {
            disable: Some(true),
            ..HealthcheckOut::default()
        });
    }
    let out = HealthcheckOut {
        test: check.test.iter().map(|part| escape(part)).collect(),
        interval: check.interval.filter(|v| *v > 0).map(format_duration),
        timeout: check.timeout.filter(|v| *v > 0).map(format_duration),
        start_period: check.start_period.filter(|v| *v > 0).map(format_duration),
        retries: check.retries,
        disable: None,
    };
    let empty = out.test.is_empty()
        && out.interval.is_none()
        && out.timeout.is_none()
        && out.start_period.is_none()
        && out.retries.is_none();
    (!empty).then_some(out)
}

#[derive(Serialize)]
struct Compose {
    version: &'static str,
    services: BTreeMap<String, ServiceOut>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    networks: BTreeMap<String, ExternalNetwork>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    volumes: BTreeMap<String, NamedVolume>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    configs: BTreeMap<String, ExternalRef>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    secrets: BTreeMap<String, ExternalRef>,
}

#[derive(Serialize)]
struct NamedVolume {
    name: String,
}

#[derive(Serialize)]
struct ExternalNetwork {
    external: bool,
    name: String,
}

#[derive(Serialize)]
struct ExternalRef {
    external: bool,
    name: String,
}

#[derive(Serialize)]
struct ServiceOut {
    image: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    entrypoint: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    command: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    environment: BTreeMap<String, String>,
    labels: BTreeMap<String, String>,
    deploy: DeployOut,
    #[serde(skip_serializing_if = "Option::is_none")]
    healthcheck: Option<HealthcheckOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logging: Option<LoggingOut>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    ulimits: BTreeMap<String, UlimitOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_grace_period: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    networks: BTreeMap<String, NetworkOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ports: Vec<PortOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    volumes: Vec<VolumeOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    configs: Vec<ConfigOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    secrets: Vec<SecretOut>,
}

#[derive(Serialize)]
struct DeployOut {
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    replicas: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    labels: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    placement: Option<PlacementOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update_config: Option<UpdateOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rollback_config: Option<UpdateOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_policy: Option<RestartOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resources: Option<ResourcesOut>,
}

#[derive(Serialize)]
struct PlacementOut {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    constraints: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    preferences: Vec<PreferenceOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_replicas_per_node: Option<u64>,
}

#[derive(Serialize)]
struct PreferenceOut {
    spread: String,
}

#[derive(Serialize)]
struct UpdateOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    parallelism: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delay: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    monitor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_failure_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<String>,
}

#[derive(Serialize, Default)]
struct RestartOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    condition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delay: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_attempts: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<String>,
}

#[derive(Serialize)]
struct ResourcesOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    limits: Option<ResourceSpecOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reservations: Option<ResourceSpecOut>,
}

#[derive(Serialize)]
struct ResourceSpecOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    cpus: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory: Option<String>,
}

#[derive(Serialize, Default)]
struct HealthcheckOut {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    test: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    interval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_period: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retries: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disable: Option<bool>,
}

#[derive(Serialize)]
struct LoggingOut {
    driver: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    options: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct UlimitOut {
    soft: i64,
    hard: i64,
}

#[derive(Serialize)]
struct NetworkOut {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
}

#[derive(Serialize)]
struct PortOut {
    target: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    published: Option<u16>,
    protocol: String,
    mode: String,
}

#[derive(Serialize)]
struct VolumeOut {
    #[serde(rename = "type")]
    kind: &'static str,
    source: String,
    target: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    read_only: bool,
}

#[derive(Serialize)]
struct ConfigOut {
    source: String,
    target: String,
}

#[derive(Serialize)]
struct SecretOut {
    source: String,
    target: String,
}

/// Re-exported for callers validating names before building `Mount`/`SecretRef`.
pub fn valid_name(name: &str) -> bool {
    is_token(name)
}
