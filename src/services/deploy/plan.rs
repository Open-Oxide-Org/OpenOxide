use std::collections::BTreeMap;

use builder::{Build, BuildStrategy};
use os::docker::core::types::ImageRef;
use os::docker::core::{Cpu, Memory, Port};
use serde_yaml_ng::{Mapping, Value as Yaml};
use sha2::{Digest, Sha256};

use super::archive::{self, ArchiveKind};
use super::engine::{Engine, Sqld};
use super::options::RuntimeOptions;
use super::patches::{PatchSet, PlannedPatch};
use super::secrets::parse_env_pairs;
use super::swarm::render::RenderOverrides;
use super::swarm::settings::TargetNode;
use super::swarm::{Mount as SwarmMount, SwarmSettings, stack_name};
use crate::models::{Service, ServiceKind};
use crate::services::agent::types::TRAEFIK_NETWORK;

pub fn container_name(service_id: u64) -> String {
    format!("openoxide-svc-{service_id}")
}

/// The services a compose file declares. Names Docker would not accept, or that the CLI could read
/// as a flag, are left out.
pub fn compose_service_names(yaml: &str) -> Vec<String> {
    let Ok(document) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml) else {
        return Vec::new();
    };
    let Some(services) = document.get("services").and_then(|services| services.as_mapping()) else {
        return Vec::new();
    };
    services
        .keys()
        .filter_map(|name| name.as_str())
        .filter(|name| {
            name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        })
        .map(str::to_string)
        .collect()
}

/// Why Docker would refuse this compose file, for the mistakes visible without running it.
pub fn compose_error(yaml: &str) -> Option<String> {
    if yaml.trim().is_empty() {
        return None;
    }
    let document = match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml) {
        Ok(document) => document,
        Err(error) => return Some(format!("Invalid YAML: {error}")),
    };
    let declares = |key: &str| document.get(key).is_some_and(|value| !value.is_null());
    match document.get("services") {
        Some(services) if services.is_mapping() => None,
        None if declares("include") => None,
        _ => Some("A compose file needs a `services:` section.".to_string()),
    }
}

/// Whether the file pulls in others, whose services it does not list itself.
pub fn compose_includes(yaml: &str) -> bool {
    serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml)
        .is_ok_and(|document| document.get("include").is_some_and(|value| !value.is_null()))
}

/// Where a database service keeps its files on the host.
pub fn data_dir(service_id: u64) -> String {
    format!("/opt/openoxide/db/{service_id}/data")
}

/// Everything a deployment will do on the host, decided before anything runs.
#[derive(Debug)]
pub enum DeployPlan {
    App {
        dir: String,
        repo_url: String,
        branch: String,
        submodules: bool,
        /// An uploaded archive, unpacked into `dir` instead of fetching `repo_url`.
        drop: Option<DropSource>,
        /// Where the build starts; its manifest files say which language the service is written in.
        source_dir: String,
        build: builder::Plan,
        builder: &'static str,
        /// Settings the chosen builder cannot apply, reported in the deploy log.
        notes: Vec<String>,
        container: Box<ContainerPlan>,
        patches: PatchSet,
    },
    Compose(ComposePlan),
    Image {
        container: Box<ContainerPlan>,
    },
    Database {
        data_dir: String,
        /// Its data mount is settled from the pulled image, see [`with_postgres_data`](super::engine::with_postgres_data).
        postgres: bool,
        container: Box<ContainerPlan>,
    },
    /// A rollback: starts an image already on the server, without fetching or building.
    Release {
        container: Box<ContainerPlan>,
    },
}

/// How a service runs on a Swarm instead of as one container: rendered into a stack file and
/// deployed from the cluster's manager.
#[derive(Clone, Debug)]
pub struct SwarmPlan {
    pub stack: String,
    pub stack_file: String,
    /// The Swarm service inside the stack: `{stack}_app`.
    pub service: String,
    pub settings: SwarmSettings,
    pub replicas: u64,
    pub is_database: bool,
    pub mounts: Vec<SwarmMount>,
    /// Where an image built on the manager is pushed so other nodes can pull it.
    pub push_to: Option<String>,
    /// Docker configs for file mounts: name and content, created before the stack deploys.
    pub configs: Vec<(String, String)>,
    /// The node the user chose; `None` leaves placement to the settings and the data pin.
    pub target_node: Option<TargetNode>,
    pub entrypoint: Vec<String>,
}

impl SwarmPlan {
    pub fn new(service_id: u64, settings: SwarmSettings, replicas: u64, is_database: bool) -> Self {
        let stack = stack_name(service_id as i64);
        Self {
            stack_file: crate::services::swarm::stacks::stack_file(&stack),
            service: format!("{stack}_app"),
            stack,
            settings,
            replicas,
            is_database,
            mounts: Vec::new(),
            push_to: None,
            configs: Vec::new(),
            target_node: None,
            entrypoint: Vec::new(),
        }
    }

    pub fn overrides(&self) -> RenderOverrides {
        RenderOverrides {
            target_node: self.target_node.clone(),
            entrypoint: self.entrypoint.clone(),
        }
    }
}

/// The archive a Drop deployment unpacks.
#[derive(Debug, PartialEq, Eq)]
pub struct DropSource {
    /// On the application's storage disk.
    pub archive: String,
    pub kind: ArchiveKind,
}

/// What a successful deployment ran, kept so it can be run again.
#[derive(Clone, Debug, Default)]
pub struct Released {
    pub image_ref: Option<String>,
    pub compose_snapshot: Option<String>,
    pub commit_sha: Option<String>,
    /// The language or framework found in the source, when this deployment read any.
    pub runtime: Option<String>,
    /// What a Swarm rollout ended as; `None` for standalone deployments.
    pub swarm: Option<SwarmRecord>,
}

/// The facts of a finished Swarm rollout the panel keeps for display and rollback.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SwarmRecord {
    /// `Version.Index` of the Swarm service before the rollout updated it.
    pub service_version: u64,
    /// The last `UpdateStatus.State`, `completed` when the rollout finished cleanly.
    pub update_state: String,
    /// `sha256:...` of the image the tasks run.
    pub image_digest: Option<String>,
    /// Node hostname that data-bearing services are kept on.
    pub pinned_node: Option<String>,
    pub pinned_node_id: Option<String>,
    pub pinned_server_id: Option<u64>,
}

impl Released {
    pub fn can_roll_back(&self, kind: ServiceKind) -> bool {
        match kind {
            ServiceKind::App => self.image_ref.is_some(),
            ServiceKind::Compose => self.compose_snapshot.is_some() || self.commit_sha.is_some(),
            ServiceKind::Database => false,
        }
    }
}

impl DeployPlan {
    /// The patch set of a plan that fetches a Git checkout; `None` for every other plan.
    pub fn patches_mut(&mut self) -> Option<&mut PatchSet> {
        match self {
            Self::App {
                drop: None, patches, ..
            } => Some(patches),
            Self::Compose(compose) if matches!(compose.source, ComposeSource::Git { .. }) => Some(&mut compose.patches),
            _ => None,
        }
    }

    pub fn patches(&self) -> Option<&PatchSet> {
        match self {
            Self::App {
                drop: None, patches, ..
            } => Some(patches),
            Self::Compose(compose) if matches!(compose.source, ComposeSource::Git { .. }) => Some(&compose.patches),
            _ => None,
        }
    }

    pub fn container(&self) -> Option<&ContainerPlan> {
        match self {
            Self::App { container, .. }
            | Self::Image { container }
            | Self::Database { container, .. }
            | Self::Release { container } => Some(container),
            Self::Compose(_) => None,
        }
    }

    pub fn swarm(&self) -> Option<&SwarmPlan> {
        self.container().and_then(|container| container.swarm.as_ref())
    }

    pub fn swarm_mut(&mut self) -> Option<&mut SwarmPlan> {
        match self {
            Self::App { container, .. }
            | Self::Image { container }
            | Self::Database { container, .. }
            | Self::Release { container } => container.swarm.as_mut(),
            Self::Compose(_) => None,
        }
    }

    /// This plan, changed to run what `release` ran.
    pub fn rolled_back(self, release: &Released) -> Result<Self, String> {
        let missing = || "The deployment kept nothing this service can roll back to.".to_string();
        match self {
            Self::App { mut container, .. } | Self::Image { mut container } | Self::Release { mut container } => {
                container.image = release.image_ref.clone().ok_or_else(missing)?;
                Ok(Self::Release { container })
            }
            Self::Compose(mut compose) => {
                if let Some(yaml) = &release.compose_snapshot {
                    compose.file = format!("{}/docker-compose.yml", compose.dir);
                    compose.source = ComposeSource::Raw { yaml: yaml.clone() };
                } else {
                    if !matches!(compose.source, ComposeSource::Git { .. }) {
                        return Err(missing());
                    }
                    compose.revision = Some(release.commit_sha.clone().ok_or_else(missing)?);
                }
                Ok(Self::Compose(compose))
            }
            Self::Database { .. } => Err(missing()),
        }
    }
}

#[derive(Debug)]
pub struct ComposePlan {
    pub dir: String,
    /// The `docker compose -p` name; the directory's own name, which stacks have always had.
    pub project: String,
    /// The compose file on the host.
    pub file: String,
    /// Written on every deploy and passed with `--env-file`.
    pub env_path: String,
    pub env_file: String,
    pub source: ComposeSource,
    /// The commit a rollback checks out after fetching the branch.
    pub revision: Option<String>,
    /// Deployed with `docker stack deploy` instead of `docker compose up`.
    pub stack: bool,
    /// The registry repository a stack's `build:` images are pushed under; `None` keeps them local.
    pub push_repo: Option<String>,
    /// The deployment, which tags the images a stack builds.
    pub release: u64,
    /// The user's command: `docker compose` arguments, or extra `stack deploy` flags.
    pub command: Vec<String>,
    pub pull: bool,
    /// Config file name and content, written to `{dir}/files`.
    pub files: Vec<(String, String)>,
    pub patches: PatchSet,
    /// What the running version was patched with, put back if this deployment fails.
    pub previous_patches: Vec<PlannedPatch>,
}

impl ComposePlan {
    /// What the names of this stack's built images start with.
    pub fn image_repo(&self) -> String {
        format!("openoxide-{}", self.project)
    }
}

/// The images `docker stack deploy` needs for services it cannot build itself.
#[derive(Debug, PartialEq, Eq)]
pub struct StackBuild {
    /// A compose file naming the image of every built service, merged over the user's.
    pub yaml: String,
    /// The services to build, each with the image it becomes.
    pub images: Vec<(String, String)>,
}

/// `None` when no service declares `build:`. `repo` is where the images go and `release` tags them,
/// so every deployment rolls out its own.
pub fn stack_build(compose: &str, repo: &str, release: u64) -> Result<Option<StackBuild>, String> {
    let unreadable = |error: serde_yaml_ng::Error| format!("The compose file could not be read: {error}");
    if compose.trim().is_empty() {
        return Ok(None);
    }
    let mut document: Yaml = serde_yaml_ng::from_str(compose).map_err(unreadable)?;
    document.apply_merge().map_err(unreadable)?;
    let Some(services) = document.get("services").and_then(Yaml::as_mapping) else {
        return Ok(None);
    };
    let built = |service: &Yaml| service.get("build").is_some_and(|build| !build.is_null());

    let slug = |name: &str| {
        name.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-")
    };
    let mut slugs = BTreeMap::<String, usize>::new();
    for (name, service) in services {
        if let Some(name) = name.as_str().filter(|_| built(service)) {
            *slugs.entry(slug(name)).or_default() += 1;
        }
    }

    let mut images = Vec::new();
    // Other services may run an image one service builds, by the name the file gave it.
    let mut renamed = BTreeMap::new();
    for (name, service) in services {
        let Some(name) = name.as_str().filter(|_| built(service)) else {
            continue;
        };
        let mut slug = slug(name);
        // `my_app` and `my-app` would otherwise build over each other's image.
        if slugs.get(&slug).is_some_and(|count| *count > 1) && slug != name {
            let hash = Sha256::digest(name.as_bytes());
            let short: String = hash.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
            slug = format!("{slug}-{short}");
        }
        let image = format!("{repo}-{slug}:{release}");
        if let Some(declared) = service.get("image").and_then(Yaml::as_str) {
            renamed.insert(declared, image.clone());
        }
        images.push((name.to_string(), image));
    }
    if images.is_empty() {
        return Ok(None);
    }

    let mut overrides = Mapping::new();
    let named = |image: &str| Yaml::Mapping(Mapping::from_iter([("image".into(), image.into())]));
    for (name, image) in &images {
        overrides.insert(name.as_str().into(), named(image));
    }
    for (name, service) in services {
        let declared = service.get("image").and_then(Yaml::as_str);
        if !built(service)
            && let Some(image) = declared.and_then(|declared| renamed.get(declared))
        {
            overrides.insert(name.clone(), named(image));
        }
    }
    let mut file = Mapping::new();
    // `stack deploy` refuses to merge files that name different versions.
    if let Some(version) = document.get("version") {
        file.insert("version".into(), version.clone());
    }
    file.insert("services".into(), Yaml::Mapping(overrides));
    let yaml = serde_yaml_ng::to_string(&file).map_err(unreadable)?;
    Ok(Some(StackBuild { yaml, images }))
}

#[derive(Debug)]
pub enum ComposeSource {
    Raw {
        yaml: String,
    },
    Git {
        repo_url: String,
        branch: String,
        checkout: String,
        submodules: bool,
    },
}

#[derive(Clone, Debug)]
pub struct ContainerPlan {
    pub name: String,
    pub service_id: u64,
    pub image: String,
    pub env: BTreeMap<String, String>,
    /// `None` binds no host port; the container is only reachable over its Docker networks.
    pub publish: Option<Publish>,
    /// The proxy network, for containers domains can route to.
    pub network: Option<&'static str>,
    /// Host directory and the path it is mounted at.
    pub mount: Option<(String, String)>,
    pub entrypoint: Option<&'static str>,
    pub command: Vec<String>,
    pub memory: Option<Memory>,
    pub cpus: Option<Cpu>,
    pub options: RuntimeOptions,
    /// Set for services whose `deploy_mode` is `swarm`; standalone plans never carry one.
    pub swarm: Option<SwarmPlan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publish {
    /// `None` listens on every interface.
    pub host_ip: Option<&'static str>,
    pub host: u16,
    pub container: u16,
}

fn port_number(port: i32) -> Result<u16, String> {
    u16::try_from(port)
        .ok()
        .filter(|port| *port > 0)
        .ok_or_else(|| "Invalid service port".to_string())
}

/// Reads Docker's `--memory` spelling: `512m`, `1g`, `1.5GB` or plain bytes.
pub fn memory_limit(limit: Option<&str>) -> Result<Option<Memory>, String> {
    let Some(limit) = limit.map(str::trim).filter(|limit| !limit.is_empty()) else {
        return Ok(None);
    };
    limit
        .parse()
        .map(Some)
        .map_err(|_| format!("Invalid memory limit \"{limit}\". Use a value such as 512m or 1g."))
}

fn cpu_limit(limit: Option<&str>) -> Result<Option<Cpu>, String> {
    let Some(limit) = limit.map(str::trim).filter(|limit| !limit.is_empty()) else {
        return Ok(None);
    };
    limit
        .parse()
        .map(Some)
        .map_err(|_| format!("Invalid CPU limit \"{limit}\". Use a number of cores such as 0.5 or 2."))
}

fn check_image(image: &str) -> Result<(), String> {
    image
        .parse::<ImageRef>()
        .map(drop)
        .map_err(|error| format!("Invalid Docker image reference: {error}."))
}

pub(super) fn non_blank(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|value| !value.is_empty())
}

/// Splits a start command into the arguments Docker passes to the container. No shell reads it, so
/// shell syntax is refused rather than passed through as literal text.
fn command_words(command: &str) -> Result<Vec<String>, String> {
    let words = shlex::split(command).ok_or("Start command has an unclosed quote.")?;
    if words
        .iter()
        .any(|word| matches!(word.as_str(), "&&" | "||" | "|" | ";" | "&" | ">" | ">>" | "<"))
    {
        return Err("Start command is not run by a shell. Put chained commands in a script.".to_string());
    }
    Ok(words)
}

/// The repository subdirectory a build starts from.
fn source_dir(checkout: &str, build_path: Option<&str>) -> Result<String, String> {
    let path = build_path.unwrap_or_default().trim_matches('/');
    if path.split('/').any(|part| part == "..") {
        return Err("Build path must be a path inside the repository.".to_string());
    }
    Ok(match path {
        "" | "." => checkout.to_string(),
        path => format!("{checkout}/{path}"),
    })
}

fn is_drop(service: &Service) -> bool {
    service
        .source_type
        .as_deref()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("DROP"))
}

/// The repository a compose service reads its file from, unless pinned to the pasted YAML.
fn compose_repository(service: &Service) -> Option<&str> {
    non_blank(&service.repo_url).filter(|_| service.source_type.as_deref() != Some("RAW"))
}

/// Where a deployment checks out the repository of a service that [`takes_patches`].
pub fn checkout_dir(service: &Service) -> Result<String, String> {
    match service.kind {
        ServiceKind::Compose => match compose_plan(service, "")?.source {
            ComposeSource::Git { checkout, .. } => Ok(checkout),
            _ => Err("This service has no repository checkout.".to_string()),
        },
        _ => Ok(app_dir(service.id)),
    }
}

fn app_dir(service_id: u64) -> String {
    format!("/opt/openoxide/apps/{service_id}")
}

/// Whether a deployment of this service fetches a Git checkout, which is what patches change.
pub fn takes_patches(service: &Service) -> bool {
    match service.kind {
        ServiceKind::App => !uses_image(service) && !is_drop(service) && non_blank(&service.repo_url).is_some(),
        ServiceKind::Compose => compose_repository(service).is_some(),
        ServiceKind::Database => false,
    }
}

/// The archive a Drop service builds, or `None` for a service that builds a repository.
fn drop_source(service: &Service) -> Result<Option<DropSource>, String> {
    if !is_drop(service) {
        return Ok(None);
    }
    let archive = non_blank(&service.drop_archive_path).ok_or("Upload an archive before deploying this service.")?;
    let kind = ArchiveKind::of_path(archive).ok_or("The stored archive has an unknown type. Upload it again.")?;
    Ok(Some(DropSource {
        archive: archive.to_string(),
        kind,
    }))
}

/// Where a Drop build starts: inside the directory the archive unpacks into, if it has just one.
pub fn drop_source_dir(service: &Service, dir: &str) -> Result<String, String> {
    let root = match non_blank(&service.drop_archive_root) {
        Some(root) => format!("{dir}/{root}"),
        None => dir.to_string(),
    };
    let build_path = archive::build_path(service.drop_build_path.as_deref().unwrap_or_default())?;
    source_dir(&root, Some(&build_path))
}

fn validate_repository<'a>(repo_url: &'a str, branch: &str) -> Result<&'a str, String> {
    if repo_url.is_empty() {
        return Err("Service has no repository URL.".to_string());
    }
    if repo_url.starts_with('-') || branch.is_empty() || branch.starts_with('-') {
        return Err("Invalid repository URL or branch.".to_string());
    }
    Ok(repo_url)
}

/// Where a compose stack lives on its host. A stack with a repository, unless pinned to the pasted
/// YAML, reads its compose file (the service's `build_path`) from a checkout of it.
pub fn compose_plan(service: &Service, env_text: &str) -> Result<ComposePlan, String> {
    let id = service.id;
    let dir = format!("/opt/openoxide/compose/{id}");
    let (file, source) = match compose_repository(service) {
        Some(repo_url) => {
            let repo_url = validate_repository(repo_url, &service.branch)?.to_string();
            let checkout = format!("{dir}/repo");
            let path = non_blank(&service.build_path)
                .map(|path| path.trim_start_matches("./").trim_matches('/'))
                .filter(|path| !path.is_empty())
                .unwrap_or("docker-compose.yml");
            if path.split('/').any(|part| part == "..") {
                return Err("Compose file path must be a path inside the repository.".to_string());
            }
            let file = format!("{checkout}/{path}");
            let source = ComposeSource::Git {
                repo_url,
                branch: service.branch.clone(),
                checkout,
                submodules: service.enable_submodules,
            };
            (file, source)
        }
        None => {
            let yaml = service.compose_yaml.clone().unwrap_or_default();
            (format!("{dir}/docker-compose.yml"), ComposeSource::Raw { yaml })
        }
    };

    Ok(ComposePlan {
        project: id.to_string(),
        env_path: format!("{dir}/.env"),
        env_file: env_text.to_string(),
        stack: service
            .compose_type
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("stack")),
        push_repo: None,
        release: 0,
        command: Vec::new(),
        pull: service.pull_images,
        revision: None,
        files: Vec::new(),
        patches: PatchSet::default(),
        previous_patches: Vec::new(),
        file,
        source,
        dir,
    })
}

/// The arguments a custom compose command adds. A leading `docker compose` (or `docker stack
/// deploy`) is accepted and dropped; the project and stack name stay the panel's.
fn compose_command(command: &str, stack: bool) -> Result<Vec<String>, String> {
    let mut words = command_words(command)?;
    let prefix: &[&str] = match stack {
        true => &["docker", "stack", "deploy"],
        false => &["docker", "compose"],
    };
    for expected in prefix {
        if words.first().is_some_and(|word| word == expected) {
            words.remove(0);
        }
    }
    if words
        .iter()
        .any(|word| word.starts_with("-p") && !stack || word.starts_with("--project-name"))
    {
        return Err("The compose command cannot change the project name.".to_string());
    }
    if stack && words.first().is_some_and(|word| !word.starts_with('-')) {
        return Err("A stack command takes only extra `docker stack deploy` flags.".to_string());
    }
    Ok(words)
}

/// A service without a build type builds its Dockerfile.
fn build_strategy(service: &Service) -> Result<(&'static str, BuildStrategy), String> {
    let owned = |value: &Option<String>| non_blank(value).map(str::to_string);
    let kind = non_blank(&service.build_type).unwrap_or("DOCKERFILE");

    Ok(match kind.to_ascii_uppercase().as_str() {
        "DOCKERFILE" => (
            "Dockerfile",
            BuildStrategy::Dockerfile {
                dockerfile: owned(&service.dockerfile_path).unwrap_or_default(),
                context: owned(&service.docker_context_path).unwrap_or_default(),
                target: owned(&service.docker_build_stage),
            },
        ),
        "NIXPACKS" => ("Nixpacks", BuildStrategy::Nixpacks),
        "RAILPACK" => (
            "Railpack",
            BuildStrategy::Railpack {
                version: owned(&service.railpack_version),
            },
        ),
        "HEROKU" => (
            "Heroku",
            BuildStrategy::Heroku {
                version: owned(&service.heroku_version),
            },
        ),
        "PAKETO" => ("Paketo", BuildStrategy::Paketo),
        "STATIC" => (
            "Static",
            BuildStrategy::Static {
                publish_directory: owned(&service.publish_directory).unwrap_or_default(),
                spa: service.is_static_spa,
            },
        ),
        _ => return Err(format!("Unsupported build type: {kind}")),
    })
}

/// An application that runs a prebuilt image instead of building its repository.
fn uses_image(service: &Service) -> bool {
    match service.source_type.as_deref() {
        Some("DOCKER") => true,
        Some(_) => false,
        None => non_blank(&service.repo_url).is_none() && non_blank(&service.image).is_some(),
    }
}

pub fn plan_deploy(service: &Service, env_text: &str, deployment_id: u64) -> Result<DeployPlan, String> {
    let id = service.id;
    let name = container_name(id);

    Ok(match service.kind {
        ServiceKind::App if uses_image(service) => {
            let image = non_blank(&service.image).ok_or("Service has no Docker image.")?;
            check_image(image)?;
            let port = port_number(service.port)?;
            let start = non_blank(&service.start_command);
            let mut command = start.map(command_words).transpose()?.unwrap_or_default();
            if let Some(arguments) = non_blank(&service.command_args) {
                command.extend(command_words(arguments)?);
            }

            DeployPlan::Image {
                container: Box::new(ContainerPlan {
                    image: image.to_string(),
                    name,
                    service_id: id,
                    env: parse_env_pairs(env_text),
                    publish: Some(Publish {
                        host_ip: Some("127.0.0.1"),
                        host: port,
                        container: port,
                    }),
                    network: Some(TRAEFIK_NETWORK),
                    mount: None,
                    entrypoint: None,
                    command,
                    memory: memory_limit(service.memory_limit.as_deref())?,
                    cpus: cpu_limit(service.cpu_limit.as_deref())?,
                    options: RuntimeOptions::default(),
                    swarm: None,
                }),
            }
        }
        ServiceKind::App => {
            let port = port_number(service.port)?;
            let drop = drop_source(service)?;
            let (repo_url, branch) = match drop {
                Some(_) => (String::new(), String::new()),
                None => {
                    let repo_url = service.repo_url.clone().unwrap_or_default();
                    let branch = service.branch.clone();
                    validate_repository(&repo_url, &branch)?;
                    (repo_url, branch)
                }
            };
            let dir = app_dir(id);
            let image = format!("{name}:{deployment_id}");
            let env = parse_env_pairs(env_text);
            let (builder, strategy) = build_strategy(service)?;
            // Dockerfile and static builds never see the runtime environment; buildpacks need it.
            let variables = match strategy {
                BuildStrategy::Dockerfile { .. } | BuildStrategy::Static { .. } => Vec::new(),
                _ => env.clone().into_iter().collect(),
            };
            // The static image is nginx, which always listens on 80.
            let container_port = match strategy {
                BuildStrategy::Static { .. } => 80,
                _ => port,
            };
            let install_command = non_blank(&service.install_command);
            let build_command = non_blank(&service.build_command);
            let start_command = non_blank(&service.start_command);
            let mut notes = Vec::new();
            if install_command.is_some() && !strategy.takes_install_command() {
                notes.push(format!("The custom install command is not used by {builder} builds."));
            }
            if build_command.is_some() && !strategy.takes_commands() {
                notes.push(format!("The custom build command is not used by {builder} builds."));
            }
            // Nixpacks and Railpack bake the start command into the image; the others override it at run.
            let arguments = match non_blank(&service.command_args) {
                Some(arguments) => command_words(arguments)?,
                None => Vec::new(),
            };
            let (entrypoint, mut command) = match (&strategy, start_command) {
                (BuildStrategy::Dockerfile { .. }, Some(start)) => (None, command_words(start)?),
                // Buildpack images only set up their environment through the launcher.
                (BuildStrategy::Heroku { .. } | BuildStrategy::Paketo, Some(start)) => {
                    let mut command = vec!["--".to_string()];
                    command.extend(command_words(start)?);
                    (Some("launcher"), command)
                }
                (BuildStrategy::Static { .. }, Some(_)) => {
                    notes.push("The custom start command is not used by Static builds.".to_string());
                    (None, Vec::new())
                }
                _ => (None, Vec::new()),
            };
            // Buildpack launchers need their `--` even when only arguments are given.
            if command.is_empty()
                && !arguments.is_empty()
                && matches!(strategy, BuildStrategy::Heroku { .. } | BuildStrategy::Paketo)
            {
                notes.push(format!("Command arguments need a start command with {builder} builds."));
            } else {
                command.extend(arguments);
            }
            let source_dir = match &drop {
                Some(_) => drop_source_dir(service, &dir)?,
                None => source_dir(&dir, service.build_path.as_deref())?,
            };
            let build = Build {
                install_command: install_command.map(str::to_string),
                build_command: build_command.map(str::to_string),
                start_command: start_command.map(str::to_string),
                source_dir: source_dir.clone(),
                image: image.clone(),
                strategy,
                variables,
            }
            .plan()
            .map_err(|error| error.to_string())?;

            DeployPlan::App {
                patches: PatchSet::default(),
                submodules: service.enable_submodules && drop.is_none(),
                drop,
                source_dir,
                build,
                builder,
                notes,
                container: Box::new(ContainerPlan {
                    image,
                    name,
                    service_id: id,
                    env,
                    publish: Some(Publish {
                        host_ip: Some("127.0.0.1"),
                        host: port,
                        container: container_port,
                    }),
                    network: Some(TRAEFIK_NETWORK),
                    mount: None,
                    entrypoint,
                    command,
                    memory: memory_limit(service.memory_limit.as_deref())?,
                    cpus: cpu_limit(service.cpu_limit.as_deref())?,
                    options: RuntimeOptions::default(),
                    swarm: None,
                }),
                dir,
                repo_url,
                branch,
            }
        }
        ServiceKind::Compose => {
            let mut compose = compose_plan(service, env_text)?;
            compose.release = deployment_id;
            if let Some(command) = non_blank(&service.start_command) {
                compose.command = compose_command(command, compose.stack)?;
            }
            DeployPlan::Compose(compose)
        }
        ServiceKind::Database => {
            let engine = Engine::of(service.db_kind.as_deref(), service.image.as_deref())?;
            let image = non_blank(&service.image).map_or_else(|| engine.default_image().to_string(), str::to_string);
            check_image(&image)?;
            let password = service.db_password_encrypted.as_ref().map(|password| password.as_str());
            let password = password.filter(|password| !password.is_empty());
            let user = service.db_user.as_deref().filter(|user| !user.is_empty());
            let db_name = service.db_name.as_deref().filter(|name| !name.is_empty());

            let sqld = matches!(engine, Engine::LibSql)
                .then(|| Sqld::of(service))
                .transpose()?;
            let mut env: BTreeMap<_, _> = engine.env(user, password, db_name).into_iter().collect();
            if let Some(sqld) = &sqld {
                env.extend(sqld.env(user, password));
            }
            env.extend(parse_env_pairs(env_text));

            // Only an explicit external port takes a host port; everything else uses the Docker network.
            let publish = match service.external_port {
                Some(external) => Some(Publish {
                    host_ip: None,
                    host: port_number(external)?,
                    container: engine.port(),
                }),
                None => None,
            };
            let data_dir = data_dir(id);
            let mut options = RuntimeOptions::default();
            let mut entrypoint = None;
            let command = match &sqld {
                Some(sqld) => {
                    for (external, container) in [
                        (service.external_grpc_port, Sqld::GRPC_PORT),
                        (service.external_admin_port, Sqld::ADMIN_PORT),
                    ] {
                        if let Some(external) = external {
                            options.ports.push(Port::tcp(port_number(external)?, container));
                        }
                    }
                    entrypoint = Some("/bin/sh");
                    sqld.command(non_blank(&service.start_command), non_blank(&service.command_args))
                }
                None => {
                    let mut command = match non_blank(&service.start_command) {
                        Some(start) => engine.keep_auth(command_words(start)?, password),
                        None => engine.command(password),
                    };
                    if let Some(arguments) = non_blank(&service.command_args) {
                        command.extend(command_words(arguments)?);
                    }
                    engine.with_query_insights(&image, command)
                }
            };

            DeployPlan::Database {
                postgres: matches!(engine, Engine::Postgres),
                container: Box::new(ContainerPlan {
                    name,
                    service_id: id,
                    env,
                    publish,
                    network: Some(TRAEFIK_NETWORK),
                    mount: Some((data_dir.clone(), engine.data_path().to_string())),
                    entrypoint,
                    command,
                    memory: memory_limit(service.memory_limit.as_deref())?,
                    cpus: cpu_limit(service.cpu_limit.as_deref())?,
                    image,
                    options,
                    swarm: None,
                }),
                data_dir,
            }
        }
    })
}
