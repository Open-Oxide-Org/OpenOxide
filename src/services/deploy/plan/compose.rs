//! Compose and stack services: where their file lives and what it declares.

use super::{command_words, non_blank, validate_repository};
use crate::models::Service;
use crate::services::deploy::patches::{PatchSet, PlannedPatch};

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

/// The repository a compose service reads its file from, unless pinned to the pasted YAML.
pub(super) fn compose_repository(service: &Service) -> Option<&str> {
    non_blank(&service.repo_url).filter(|_| service.source_type.as_deref() != Some("RAW"))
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
pub(super) fn compose_command(command: &str, stack: bool) -> Result<Vec<String>, String> {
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
