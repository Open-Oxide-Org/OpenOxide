use agent_proto::message::StreamKind;
use std::path::Path;
use std::time::Duration;

use agent_proto::rpc::{HostFileChange, HostFileOp, HostFileRead};
use host_tasks::{
    DeployProxyService, EnsureOverlays, HostTask, Overlay, ProxyCheck, ProxyFiles, ProxyRuntimeCheck, ProxyService,
    ReplaceProxyContainer, Secret, StageProxyFiles, WriteProxyRoute, mounts_dir, wait_for_proxy, web_port_listening,
};
use laravel::model::update;
use os::OsCli;
use os::docker::core::types::NodeRole;
use os::docker::core::{Mount, Port};
use os::docker::handles::RestartPolicy;
use os::docker::query::filter::{ContainerFilter, TaskDesiredState, TaskFilter};
use os::docker::{DockerCli, TaskState};
use os::exec::{ExecError, ExecStreamEvent};
use os::network::listening::{ListeningSocket, SocketProtocol};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::models::{ProxyMode, ProxyStatus, Server};
use crate::services::agent::types::{
    ProxyStatusReport, SWARM_INTERNAL_NETWORK, SWARM_NETWORK, TRAEFIK_CONTAINER, TRAEFIK_CONTAINER_DIR,
    TRAEFIK_HOST_DIR, TRAEFIK_IMAGE, TRAEFIK_NETWORK, parse_traefik_routes, render_legacy_traefik_config,
    render_traefik_config,
};
use crate::services::server::executor::{Route, ServerExecutor};
use crate::services::server::host_files;
use crate::services::server::tasks;
use crate::services::swarm;
use crate::services::swarm::stacks::{
    EDGE_NODE_LABEL, TRAEFIK_SERVICE, TRAEFIK_STACK, render_traefik_stack, stack_file,
};

const HOST_TIMEOUT: Duration = Duration::from_secs(20);
/// The most of one proxy file that is opened.
const VIEW_BYTES: u64 = 2 << 20;
const LOG_LINES: usize = 2000;
const CONFIG_MODE: u32 = 0o644;
const ACME_MODE: u32 = 0o600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyLifecycle {
    Start,
    Stop,
    Restart,
}

impl ProxyLifecycle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    pub fn resulting_status(self) -> ProxyStatus {
        match self {
            Self::Start | Self::Restart => ProxyStatus::Running,
            Self::Stop => ProxyStatus::Stopped,
        }
    }
}

pub fn map_proxy_status(raw: &str) -> ProxyStatus {
    match raw {
        "running" => ProxyStatus::Running,
        "stopped" => ProxyStatus::Stopped,
        "not_installed" => ProxyStatus::NotInstalled,
        _ => ProxyStatus::Error,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TraefikFileTreeNode {
    pub name: String,
    /// What the tree shows; `name` stays the on-disk file name Traefik reads.
    pub display_name: String,
    pub relative_path: String,
    pub node_type: &'static str,
    pub size: u64,
    pub is_readonly: bool,
    pub modified_at: u64,
    pub children: Vec<TraefikFileTreeNode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TraefikFileContent {
    pub path: String,
    pub content: String,
    pub is_readonly: bool,
}

pub fn sanitize_traefik_path(relative_path: &str, for_write: bool) -> Result<(String, bool), String> {
    let decoded = urlencoding::decode(relative_path.trim()).map_err(|_| "Invalid file path.".to_string())?;
    let clean = decoded.trim_start_matches('/');
    if clean.is_empty() {
        return Err("File path is required.".to_string());
    }
    // A second layer of encoding (`%252e`) would survive one decode, so any leftover `%` is refused.
    if clean.contains(['\0', '\\', '%']) {
        return Err("Invalid file path.".to_string());
    }
    let path = Path::new(clean);
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir))
    {
        return Err("Path traversal is not allowed.".to_string());
    }

    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if matches!(ext, "key" | "pem") || (ext == "json" && name.starts_with("acme")) {
        return Err("Private key files are not accessible.".to_string());
    }
    let is_yaml = matches!(ext, "yml" | "yaml");
    let is_readonly_ext = matches!(ext, "json" | "crt" | "log");

    if !is_yaml && !is_readonly_ext {
        return Err("Only .yml, .yaml, .json, .crt, and .log files are accessible.".to_string());
    }
    if for_write && !is_yaml {
        return Err("Only .yml and .yaml files can be modified.".to_string());
    }

    Ok((clean.to_string(), !is_yaml))
}

pub fn sanitize_traefik_directory(relative_path: &str) -> Result<String, String> {
    let clean = relative_path.trim().trim_matches('/');
    let hidden_or_empty = |segment: &str| segment.is_empty() || segment.starts_with('.');
    if clean.contains(['\0', '\\']) || clean.split('/').any(hidden_or_empty) {
        return Err("Invalid folder path.".to_string());
    }
    // `list_files` reads three levels, so a deeper folder could never hold a visible file.
    if clean.split('/').count() > 2 {
        return Err("Folders can be at most two levels deep.".to_string());
    }
    Ok(clean.to_string())
}

pub async fn create_directory(server: &Server, relative_path: &str) -> Result<String, String> {
    let clean = sanitize_traefik_directory(relative_path)?;
    let executor = ServerExecutor::new(server)?;
    let full_path = format!("{TRAEFIK_HOST_DIR}/{clean}");
    if exists(&executor, &full_path).await? {
        return Err(format!("{clean} already exists."));
    }
    create_dir(&executor, &full_path).await?;
    Ok(clean)
}

/// Replaces a file the panel generates under `dynamic/`, which Traefik reloads by itself.
pub(crate) async fn write_dynamic(executor: &ServerExecutor, name: &str, content: &str) -> Result<(), String> {
    if write_route_on_host(executor, name, Some(content)).await? {
        return Ok(());
    }
    let ops = vec![mkdir("dynamic"), write_op(&format!("dynamic/{name}"), content, false)];
    if let Some(changes) = host_files::apply(executor, TRAEFIK_HOST_DIR, ops).await {
        return changes.map(drop);
    }
    let dir = format!("{TRAEFIK_HOST_DIR}/dynamic");
    create_dir(executor, &dir).await?;
    replace_file(executor, &format!("{dir}/{name}"), content).await
}

pub(crate) async fn remove_dynamic(executor: &ServerExecutor, name: &str) -> Result<(), String> {
    if write_route_on_host(executor, name, None).await? {
        return Ok(());
    }
    let delete = vec![HostFileOp::Delete {
        path: format!("dynamic/{name}"),
    }];
    if let Some(changes) = host_files::apply(executor, TRAEFIK_HOST_DIR, delete).await {
        return changes.map(drop);
    }
    let path = format!("{TRAEFIK_HOST_DIR}/dynamic/{name}");
    if exists(executor, &path).await? {
        delete_host_file(executor, &path).await?;
    }
    Ok(())
}

/// Hands the route change to the host's agent. `false` when it takes no tasks and nothing was done.
/// The config holds password hashes, so it never goes through the mailbox.
async fn write_route_on_host(executor: &ServerExecutor, name: &str, content: Option<&str>) -> Result<bool, String> {
    let task = WriteProxyRoute {
        dir: format!("{TRAEFIK_HOST_DIR}/dynamic"),
        file: name.to_string(),
        config: content.map(Secret::new),
    };
    on_host(executor, task.into()).await
}

async fn on_host(executor: &ServerExecutor, task: HostTask) -> Result<bool, String> {
    if !tasks::takes_tasks(executor).await {
        return Ok(false);
    }
    let done = tasks::on_link(executor, &task, laravel::str::random(32), &mut |_| {}).await?;
    Ok(done.is_some())
}

/// Removes a user-editable YAML file; the static `traefik.yml` is never deletable.
pub async fn delete_file(server: &Server, relative_path: &str) -> Result<String, String> {
    let (clean, _) = sanitize_traefik_path(relative_path, true)?;
    if clean == "traefik.yml" {
        return Err("traefik.yml is the proxy's static config and cannot be deleted.".to_string());
    }
    let executor = ServerExecutor::new(server)?;
    let delete = vec![HostFileOp::Delete { path: clean.clone() }];
    if let Some(changes) = host_files::apply(&executor, TRAEFIK_HOST_DIR, delete).await {
        return match changes?.first() {
            Some(HostFileChange::Unchanged) => Err(format!("{clean} does not exist.")),
            _ => Ok(clean),
        };
    }
    let full_path = format!("{TRAEFIK_HOST_DIR}/{clean}");
    if !exists(&executor, &full_path).await? {
        return Err(format!("{clean} does not exist."));
    }
    delete_host_file(&executor, &full_path).await?;
    Ok(clean)
}

pub async fn list_files(server: &Server) -> Result<Vec<TraefikFileTreeNode>, String> {
    let executor = ServerExecutor::new(server)?;
    let entries = match host_files::tree(&executor, TRAEFIK_HOST_DIR, 3).await {
        Some(entries) => entries?
            .into_iter()
            .map(|entry| TreeEntry {
                path: entry.path,
                is_directory: entry.is_directory,
                size: entry.size,
                modified_at: entry.modified_at,
            })
            .collect(),
        None => find_entries(&executor).await?,
    };
    let entries: Vec<TreeEntry> = entries
        .into_iter()
        .filter(|entry| {
            if entry.is_directory {
                sanitize_traefik_directory(&entry.path).is_ok()
            } else {
                sanitize_traefik_path(&entry.path, false).is_ok()
            }
        })
        .collect();

    let mut tree = build_file_tree(entries);
    if !tree.iter().any(|node| node.name == "dynamic") {
        tree.insert(0, directory_node("dynamic", "dynamic"));
    }
    Ok(tree)
}

/// The same listing through `find`, for servers whose host has no tree call.
async fn find_entries(executor: &ServerExecutor) -> Result<Vec<TreeEntry>, String> {
    let exists = executor
        .exec("test", &["-d", TRAEFIK_HOST_DIR], b"", Duration::from_secs(20))
        .await?;
    if exists.code != 0 {
        return Ok(Vec::new());
    }

    let find = [
        TRAEFIK_HOST_DIR,
        "-mindepth",
        "1",
        "-maxdepth",
        "3",
        "(",
        "-type",
        "d",
        "-o",
        "-type",
        "f",
        "(",
        "-name",
        "*.yml",
        "-o",
        "-name",
        "*.yaml",
        "-o",
        "-name",
        "*.json",
        "-o",
        "-name",
        "*.crt",
        "-o",
        "-name",
        "*.log",
        ")",
        ")",
        "-exec",
        "stat",
        "-c",
        "%F\t%n\t%s\t%Y",
        "{}",
        "+",
    ];
    let stdout = host_tool(executor, "find", &find).await?;
    let prefix = format!("{TRAEFIK_HOST_DIR}/");
    let mut entries: Vec<TreeEntry> = Vec::new();

    for line in stdout.lines() {
        let mut parts = line.splitn(4, '\t');
        let is_directory = parts.next() == Some("directory");
        let full_path = parts.next().unwrap_or_default().trim();
        let Some(rel) = full_path.strip_prefix(&prefix) else {
            continue;
        };
        let size = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let modified_at = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        entries.push(TreeEntry {
            path: rel.to_string(),
            is_directory,
            size,
            modified_at,
        });
    }
    Ok(entries)
}

pub async fn read_file(server: &Server, relative_path: &str) -> Result<TraefikFileContent, String> {
    let (clean, is_readonly) = sanitize_traefik_path(relative_path, false)?;
    let executor = ServerExecutor::new(server)?;
    let full_path = format!("{TRAEFIK_HOST_DIR}/{clean}");
    // Access logs grow without bound, so only their tail is shown.
    let read = HostFileRead {
        path: clean.clone(),
        max_bytes: VIEW_BYTES,
        from_end: clean.ends_with(".log"),
        ..Default::default()
    };
    let content = if let Some(content) = host_files::read(&executor, TRAEFIK_HOST_DIR, vec![read]).await {
        let content = content?;
        let Some((info, bytes)) = content.entries().next().filter(|(info, _)| info.found) else {
            return Err(format!("{clean} does not exist."));
        };
        let text = String::from_utf8_lossy(bytes);
        if clean.ends_with(".log") {
            last_lines(&text, LOG_LINES)
        } else if info.truncated {
            return Err(format!("{clean} is too large to open."));
        } else {
            text.into_owned()
        }
    } else if clean.ends_with(".log") {
        host_tool(&executor, "tail", &["-n", "2000", &full_path]).await?
    } else {
        read_host_file(&executor, &full_path).await?
    };
    Ok(TraefikFileContent {
        path: clean,
        content,
        is_readonly,
    })
}

pub async fn write_file(
    server: &Server,
    relative_path: &str,
    content: &str,
    skip_validation: bool,
    create_only: bool,
) -> Result<(), String> {
    let (clean, _) = sanitize_traefik_path(relative_path, true)?;
    if !skip_validation {
        validate_yaml(content)?;
    }
    let executor = ServerExecutor::new(server)?;
    let full_path = format!("{TRAEFIK_HOST_DIR}/{clean}");
    // Input trimming strips the final newline.
    let text = format!("{}\n", content.trim_end());
    let parents = clean.rsplit_once('/').map_or("", |(parents, _)| parents);
    let ops = vec![mkdir(parents), write_op(&clean, &text, create_only)];
    if let Some(changes) = host_files::apply(&executor, TRAEFIK_HOST_DIR, ops).await {
        return match changes?.last() {
            Some(HostFileChange::Exists) => Err(format!("{clean} already exists.")),
            _ => Ok(()),
        };
    }
    if create_only && exists(&executor, &full_path).await? {
        return Err(format!("{clean} already exists."));
    }
    let parent_dir = Path::new(&full_path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| TRAEFIK_HOST_DIR.to_string());

    create_dir(&executor, &parent_dir).await?;
    replace_file(&executor, &full_path, &text).await
}

fn validate_yaml(content: &str) -> Result<(), String> {
    serde_yaml_ng::from_str::<serde_yaml_ng::Value>(content)
        .map(drop)
        .map_err(|error| format!("Invalid YAML: {error}"))
}

fn mkdir(path: &str) -> HostFileOp {
    HostFileOp::Mkdir { path: path.to_string() }
}

/// An atomic write that keeps the previous version as `<file>.bak`.
fn write_op(path: &str, content: &str, create_only: bool) -> HostFileOp {
    HostFileOp::Write {
        path: path.to_string(),
        content: content.to_string(),
        mode: CONFIG_MODE,
        backup: true,
        create_only,
    }
}

fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines[lines.len().saturating_sub(count)..].concat()
}

async fn exists(executor: &ServerExecutor, path: &str) -> Result<bool, String> {
    let test = executor
        .exec("test", &["-e", path], b"", Duration::from_secs(20))
        .await?;
    Ok(test.code == 0)
}

/// Keeps the previous version as `<file>.bak` and renames over the target so Traefik never reads a
/// partial file. The file provider loads neither `.bak` nor `.tmp`.
async fn replace_file(executor: &ServerExecutor, path: &str, content: &str) -> Result<(), String> {
    if exists(executor, path).await? {
        if read_host_file(executor, path).await? == content {
            return Ok(());
        }
        let builders = executor.builders(HOST_TIMEOUT);
        let backup = OsCli::new(&builders)
            .file(path)
            .copy(format!("{path}.bak"))
            .force(false)
            .preserve(true)
            .command();
        host_command(executor, backup).await?;
    }
    let staged = format!("{path}.tmp");
    let builders = executor.builders(HOST_TIMEOUT);
    let os = OsCli::new(&builders);
    os.file(&staged)
        .write(content)
        .execute()
        .await
        .map_err(|error| format!("write {staged} failed: {error}"))?;
    let rename = os.file(&staged).move_to(path).force().command();
    host_command(executor, rename).await.map(drop)
}

async fn create_dir(executor: &ServerExecutor, path: &str) -> Result<(), String> {
    let builders = executor.builders(HOST_TIMEOUT);
    OsCli::new(&builders)
        .dir(path)
        .create()
        .parents(true)
        .run()
        .await
        .map(drop)
        .map_err(|error| format!("mkdir {path} failed: {error}"))
}

async fn read_host_file(executor: &ServerExecutor, path: &str) -> Result<String, String> {
    let builders = executor.builders(HOST_TIMEOUT);
    let read = OsCli::new(&builders).file(path).read().command();
    host_command(executor, read).await
}

async fn delete_host_file(executor: &ServerExecutor, path: &str) -> Result<(), String> {
    let builders = executor.builders(HOST_TIMEOUT);
    let delete = OsCli::new(&builders).file(path).delete().command();
    host_command(executor, delete).await.map(drop)
}

/// [`host_tool`] for a command described by a typed `os` builder.
async fn host_command(executor: &ServerExecutor, (program, args): (&str, Vec<String>)) -> Result<String, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    host_tool(executor, program, &args).await
}

/// Runs a program that is not on the host's exec allow-list (`cat`, `find`, `touch`...) inside the
/// Traefik image with the proxy directory mounted at the same path. Over SSH it runs directly.
async fn host_tool(executor: &ServerExecutor, program: &str, args: &[&str]) -> Result<String, String> {
    let output = match executor.route() {
        Route::Ssh => executor.exec(program, args, b"", Duration::from_secs(20)).await?,
        Route::Agent => return in_traefik_image(executor, program, args).await,
    };
    output.into_success()
}

async fn in_traefik_image(executor: &ServerExecutor, program: &str, args: &[&str]) -> Result<String, String> {
    let output = executor
        .docker(Duration::from_secs(120))
        .containers()
        .create(TRAEFIK_IMAGE)
        .rm()
        .entrypoint([program])
        .mount(Mount::bind(TRAEFIK_HOST_DIR, TRAEFIK_HOST_DIR))
        .command(args.iter().copied())
        .run()
        .await
        .map_err(|error| error.to_string())?;
    Ok(output.stdout)
}

struct TreeEntry {
    path: String,
    is_directory: bool,
    size: u64,
    modified_at: u64,
}

fn build_file_tree(entries: Vec<TreeEntry>) -> Vec<TraefikFileTreeNode> {
    let mut root: Vec<TraefikFileTreeNode> = Vec::new();

    for entry in entries {
        let segments: Vec<&str> = entry.path.split('/').filter(|s| !s.is_empty()).collect();
        insert_tree_node(&mut root, &segments, "", &entry);
    }

    sort_tree(&mut root);
    root
}

fn insert_tree_node(nodes: &mut Vec<TraefikFileTreeNode>, segments: &[&str], prefix: &str, entry: &TreeEntry) {
    let Some((&head, rest)) = segments.split_first() else {
        return;
    };
    let rel_path = if prefix.is_empty() {
        head.to_string()
    } else {
        format!("{prefix}/{head}")
    };

    if rest.is_empty() && !entry.is_directory {
        nodes.push(TraefikFileTreeNode {
            name: head.to_string(),
            display_name: head.to_string(),
            relative_path: rel_path,
            node_type: "file",
            size: entry.size,
            is_readonly: !(head.ends_with(".yml") || head.ends_with(".yaml")),
            modified_at: entry.modified_at,
            children: Vec::new(),
        });
        return;
    }

    let pos = nodes
        .iter()
        .position(|n| n.node_type == "directory" && n.name == head)
        .unwrap_or_else(|| {
            nodes.push(directory_node(head, &rel_path));
            nodes.len() - 1
        });

    insert_tree_node(&mut nodes[pos].children, rest, &rel_path, entry);
}

fn directory_node(name: &str, relative_path: &str) -> TraefikFileTreeNode {
    TraefikFileTreeNode {
        name: name.to_string(),
        display_name: name.to_string(),
        relative_path: relative_path.to_string(),
        node_type: "directory",
        size: 0,
        is_readonly: false,
        modified_at: 0,
        children: Vec::new(),
    }
}

fn sort_tree(nodes: &mut [TraefikFileTreeNode]) {
    nodes.sort_by(|a, b| {
        let a_dir = a.node_type == "directory";
        let b_dir = b.node_type == "directory";
        b_dir.cmp(&a_dir).then_with(|| a.name.cmp(&b.name))
    });
    for node in nodes {
        if !node.children.is_empty() {
            sort_tree(&mut node.children);
        }
    }
}

/// The proxy as a Swarm service: running when a task is, stopped when none is wanted.
async fn swarm_service_state(docker: &DockerCli) -> Result<(String, Option<String>), String> {
    let service = match docker.services().inspect(TRAEFIK_SERVICE).await {
        Ok(service) => service,
        Err(ExecError::CommandFailed { .. }) => return Ok(("not_installed".to_string(), None)),
        Err(error) => return Err(error.to_string()),
    };
    let image = service.spec.task_template["ContainerSpec"]["Image"]
        .as_str()
        .map(|image| image.split('@').next().unwrap_or(image).to_string());
    let tasks = docker
        .services()
        .ps(TRAEFIK_SERVICE)
        .filter(TaskFilter::desired_state(TaskDesiredState::Running))
        .run_json()
        .await
        .map_err(|error| error.to_string())?;
    let status = if tasks.is_empty() {
        "stopped"
    } else if tasks.iter().any(|task| task.state() == TaskState::Running) {
        "running"
    } else {
        "error"
    };

    Ok((status.to_string(), image))
}

pub async fn status(server: &Server) -> Result<ProxyStatusReport, String> {
    let executor = ServerExecutor::new(server)?;
    let docker = executor.docker(Duration::from_secs(20));
    let containers = docker.containers();
    let line = if server.proxy_runtime() == ProxyMode::SwarmService {
        String::new()
    } else {
        match containers
            .inspect_cmd(TRAEFIK_CONTAINER)
            .format("{{.State.Status}}\t{{.Config.Image}}\t{{.State.StartedAt}}")
            .run()
            .await
        {
            Ok(output) => output.stdout,
            Err(ExecError::CommandFailed { .. }) => String::new(),
            Err(error) => return Err(error.to_string()),
        }
    };
    let line = line.trim();
    let (status, image, started_at) = if server.proxy_runtime() == ProxyMode::SwarmService {
        let (status, image) = swarm_service_state(&docker).await?;
        (status, image, None)
    } else if line.is_empty() {
        ("not_installed".to_string(), None, None)
    } else {
        let mut parts = line.splitn(3, '\t');
        let mapped = match parts.next().unwrap_or_default().trim() {
            "running" => "running",
            "exited" | "created" | "paused" | "dead" => "stopped",
            _ => "error",
        };
        let mut next = || {
            parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let image = next();
        let started_at = next();
        (mapped.to_string(), image, started_at)
    };

    let routes = containers
        .ps()
        .filter(ContainerFilter::label("traefik.enable", "true"))
        .format("{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Labels}}")
        .run()
        .await
        .map(|out| parse_traefik_routes(&out.stdout))
        .unwrap_or_default();

    Ok(ProxyStatusReport {
        status,
        image,
        started_at,
        routes,
    })
}

/// Gets Traefik running: a running proxy is left alone unless it cannot serve the panel's files or still
/// has an outdated generated config, and a stopped one is started as is. Resolves to whether anything
/// was started.
pub async fn ensure(server: &Server) -> Result<bool, String> {
    ensure_network(&ServerExecutor::new(server)?.docker(Duration::from_secs(30))).await?;
    let swarm_service = server.proxy_runtime() == ProxyMode::SwarmService;
    match status(server).await?.status.as_str() {
        "running" if (swarm_service || mounts_panel_dir(server).await?) && !has_outdated_config(server).await? => {
            return Ok(false);
        }
        "stopped" => {
            lifecycle(server, ProxyLifecycle::Start).await?;
        }
        _ => {
            let email = server
                .acme_contact(server.proxy_acme_email.as_deref())
                .await
                .map_err(|error| error.to_string())?;
            let mut stored = server.clone();
            update!(stored {
                proxy_acme_email: email.as_deref(),
            })
            .await
            .map_err(|error| error.to_string())?;
            apply(
                server,
                email.as_deref(),
                server.proxy_https_enabled,
                server.proxy_http_redirect,
                server.proxy_config_yml.as_deref(),
            )
            .await?;
        }
    }
    Ok(true)
}

/// A container left by another install reads its own directory, so every domain written here would 404.
async fn mounts_panel_dir(server: &Server) -> Result<bool, String> {
    let mounts = ServerExecutor::new(server)?
        .docker(Duration::from_secs(20))
        .containers()
        .inspect_cmd(TRAEFIK_CONTAINER)
        .format("{{range .Mounts}}{{println .Source .Destination}}{{end}}")
        .run()
        .await
        .map_err(|error| error.to_string())?
        .stdout;
    Ok(mounts_dir(&mounts, TRAEFIK_HOST_DIR, TRAEFIK_CONTAINER_DIR))
}

/// Only an untouched generated file counts, so hand edits are never replaced.
async fn has_outdated_config(server: &Server) -> Result<bool, String> {
    if server
        .proxy_config_yml
        .as_deref()
        .is_some_and(|yml| !yml.trim().is_empty())
    {
        return Ok(false);
    }
    let executor = ServerExecutor::new(server)?;
    let read = vec![host_files::whole("traefik.yml", VIEW_BYTES)];
    let content = if let Some(content) = host_files::read(&executor, TRAEFIK_HOST_DIR, read).await {
        match content?.entries().next() {
            Some((info, bytes)) if info.found => String::from_utf8_lossy(bytes).into_owned(),
            _ => return Ok(false),
        }
    } else {
        let path = format!("{TRAEFIK_HOST_DIR}/traefik.yml");
        if !exists(&executor, &path).await? {
            return Ok(false);
        }
        read_host_file(&executor, &path).await?
    };
    let stale = stale_configs(server);
    Ok(stale.contains(&content))
}

/// The generated `traefik.yml` variants that [`ensure`] would replace. Empty with a custom one.
fn stale_configs(server: &Server) -> Vec<String> {
    if server
        .proxy_config_yml
        .as_deref()
        .is_some_and(|yml| !yml.trim().is_empty())
    {
        return Vec::new();
    }
    let (email, https) = (server.proxy_acme_email.as_deref(), server.proxy_https_enabled);
    let swarm = server.traefik_swarm_provider();
    let current = render_traefik_config(email, https, server.proxy_http_redirect, swarm);
    let mut stale = Vec::new();
    for redirect in [true, false] {
        stale.push(render_traefik_config(email, https, redirect, swarm));
        if !swarm {
            stale.push(render_legacy_traefik_config(email, https, redirect));
        }
    }
    stale.retain(|config| *config != current);
    stale
}

/// What the host checks in place of [`ensure`] while it deploys; a proxy that fails it is ensured.
pub(crate) fn health_check(server: &Server) -> ProxyCheck {
    let runtime = match server.proxy_runtime() {
        ProxyMode::SwarmService => ProxyRuntimeCheck::Service {
            name: TRAEFIK_SERVICE.to_string(),
        },
        ProxyMode::Container => ProxyRuntimeCheck::Container {
            name: TRAEFIK_CONTAINER.to_string(),
            mount_source: TRAEFIK_HOST_DIR.to_string(),
            mount_target: TRAEFIK_CONTAINER_DIR.to_string(),
        },
    };
    ProxyCheck {
        runtime,
        config_path: format!("{TRAEFIK_HOST_DIR}/traefik.yml"),
        stale_configs: stale_configs(server),
    }
}

pub(crate) async fn ensure_network(docker: &DockerCli) -> Result<(), String> {
    host_tasks::ensure_network(docker, TRAEFIK_NETWORK).await
}

pub async fn apply(
    server: &Server,
    acme_email: Option<&str>,
    https_enabled: bool,
    http_redirect: bool,
    config_yml: Option<&str>,
) -> Result<String, String> {
    match server.proxy_runtime() {
        ProxyMode::Container => apply_container(server, acme_email, https_enabled, http_redirect, config_yml).await,
        ProxyMode::SwarmService => {
            apply_swarm_service(server, acme_email, https_enabled, http_redirect, config_yml).await
        }
    }
}

fn config_text(
    acme_email: Option<&str>,
    https_enabled: bool,
    http_redirect: bool,
    config_yml: Option<&str>,
    swarm: bool,
) -> String {
    match config_yml.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => format!("{custom}\n"),
        None => render_traefik_config(acme_email, https_enabled, http_redirect, swarm),
    }
}

/// The Swarm's shared networks, created on the host when its agent can.
async fn ensure_overlays(executor: &ServerExecutor) -> Result<(), String> {
    let task = HostTask::from(EnsureOverlays {
        overlays: vec![
            Overlay {
                name: SWARM_NETWORK.to_string(),
                attachable: true,
            },
            Overlay {
                name: SWARM_INTERNAL_NETWORK.to_string(),
                attachable: false,
            },
        ],
    });
    if on_host(executor, task).await? {
        return Ok(());
    }
    swarm::ensure_overlay_networks(&executor.docker(Duration::from_secs(60)))
        .await
        .map(drop)
}

/// Writes what both runtimes read from the proxy directory: the static config, the default
/// middlewares, the log directory and a private certificate store.
async fn stage_host_files(executor: &ServerExecutor, config_content: &str) -> Result<(), String> {
    let yml_path = format!("{TRAEFIK_HOST_DIR}/traefik.yml");
    let acme_path = format!("{TRAEFIK_HOST_DIR}/acme.json");
    let dynamic_dir = format!("{TRAEFIK_HOST_DIR}/dynamic");
    let task = StageProxyFiles {
        files: ProxyFiles {
            dir: TRAEFIK_HOST_DIR.to_string(),
            network: TRAEFIK_NETWORK.to_string(),
            config: config_content.to_string(),
            default_middlewares: platform::utils::setup::traefik::default_middlewares(),
        },
    };
    if on_host(executor, task.into()).await? {
        return Ok(());
    }
    ensure_network(&executor.docker(Duration::from_secs(30))).await?;
    let ops = vec![
        mkdir("dynamic"),
        mkdir("logs"),
        HostFileOp::Write {
            path: "dynamic/middlewares.yml".to_string(),
            content: platform::utils::setup::traefik::default_middlewares(),
            mode: CONFIG_MODE,
            backup: false,
            create_only: true,
        },
        write_op("traefik.yml", config_content, false),
        HostFileOp::Touch {
            path: "acme.json".to_string(),
            mode: ACME_MODE,
        },
    ];
    if let Some(changes) = host_files::apply(executor, TRAEFIK_HOST_DIR, ops).await {
        return changes.map(drop);
    }
    create_dir(executor, &dynamic_dir).await?;
    let middlewares_path = format!("{dynamic_dir}/middlewares.yml");
    if !exists(executor, &middlewares_path).await? {
        replace_file(
            executor,
            &middlewares_path,
            &platform::utils::setup::traefik::default_middlewares(),
        )
        .await?;
    }
    create_dir(executor, &format!("{TRAEFIK_HOST_DIR}/logs")).await?;
    replace_file(executor, &yml_path, config_content).await?;
    in_traefik_image(executor, "touch", &[&acme_path]).await?;
    in_traefik_image(executor, "chmod", &["600", &acme_path]).await?;
    Ok(())
}

/// Runs on the host when its agent can, so that a dropped link cannot leave it without a proxy.
async fn replace_container(executor: &ServerExecutor, swarm: bool) -> Result<(), String> {
    let task = HostTask::from(ReplaceProxyContainer {
        name: TRAEFIK_CONTAINER.to_string(),
        image: TRAEFIK_IMAGE.to_string(),
        network: TRAEFIK_NETWORK.to_string(),
        ports: vec![Port::tcp(80, 80), Port::tcp(443, 443)],
        mounts: vec![
            Mount::bind_ro("/var/run/docker.sock", "/var/run/docker.sock"),
            Mount::bind(TRAEFIK_HOST_DIR, TRAEFIK_CONTAINER_DIR),
        ],
        restart: RestartPolicy::UnlessStopped,
        extra_network: swarm.then(|| SWARM_NETWORK.to_string()),
    });
    if on_host(executor, task.clone()).await? {
        return Ok(());
    }
    let commands = executor.builders(Duration::from_secs(90));
    tasks::from_here(Some(executor), &commands, task, &mut |_| {})
        .await
        .map(drop)
        .map_err(String::from)
}

/// A missing container is the normal first-run case, so a failed `rm` is not an error.
async fn remove_container(executor: &ServerExecutor) -> Result<(), String> {
    let removed = executor
        .docker(Duration::from_secs(30))
        .container(TRAEFIK_CONTAINER)
        .remove()
        .force()
        .run()
        .await;
    match removed {
        Err(error) if !matches!(error, ExecError::CommandFailed { .. }) => Err(error.to_string()),
        _ => Ok(()),
    }
}

async fn apply_container(
    server: &Server,
    acme_email: Option<&str>,
    https_enabled: bool,
    http_redirect: bool,
    config_yml: Option<&str>,
) -> Result<String, String> {
    let executor = ServerExecutor::new(server)?;
    let swarm = server.traefik_swarm_provider();
    let config_content = config_text(acme_email, https_enabled, http_redirect, config_yml, swarm);
    stage_host_files(&executor, &config_content).await?;
    if swarm {
        ensure_overlays(&executor).await?;
    }
    replace_container(&executor, swarm).await?;

    Ok(match executor.route() {
        Route::Agent => "Traefik applied via the agent host.",
        Route::Ssh => "Traefik applied over SSH.",
    }
    .into())
}

/// Runs Traefik as a one-replica Swarm service on this manager, which must be the Swarm's own
/// server: the container is removed only after the stack file is staged, and brought back if the
/// service does not come up with 80/443 published in `host` mode.
pub async fn apply_swarm_service(
    server: &Server,
    acme_email: Option<&str>,
    https_enabled: bool,
    http_redirect: bool,
    config_yml: Option<&str>,
) -> Result<String, String> {
    let executor = ServerExecutor::new(server)?;
    let docker = executor.docker(Duration::from_secs(60));
    let status = swarm::status(&docker).await?;
    if !status.manager {
        return Err("Traefik can run as a Swarm service only on a Swarm manager.".to_string());
    }
    ensure_overlays(&executor).await?;

    let config_content = config_text(acme_email, https_enabled, http_redirect, config_yml, true);
    stage_host_files(&executor, &config_content).await?;
    let edge = edge_labelled(&docker, &status).await;
    if let Err(error) = replace_with_service(&executor, render_traefik_stack(edge)).await? {
        let rolled_back =
            restore_container(server, &executor, acme_email, https_enabled, http_redirect, config_yml).await;
        return Err(match rolled_back {
            Ok(()) => format!("{error} The previous Traefik container was restored."),
            Err(restore) => format!("{error} Restoring the previous Traefik container also failed: {restore}"),
        });
    }

    Ok("Traefik is running as the Swarm service openoxide-traefik.".to_string())
}

/// The container out and the service in, on the host when its agent can. The outer error leaves the
/// container running; the inner one means it has to be brought back.
async fn replace_with_service(executor: &ServerExecutor, stack: String) -> Result<Result<(), String>, String> {
    if tasks::takes_tasks(executor).await {
        let task = HostTask::from(DeployProxyService {
            proxy: ProxyService {
                container: TRAEFIK_CONTAINER.to_string(),
                stack: TRAEFIK_STACK.to_string(),
                service: TRAEFIK_SERVICE.to_string(),
                file: stack_file(TRAEFIK_STACK),
                yaml: stack.clone(),
            },
        });
        match on_host(executor, task).await {
            Ok(true) => return Ok(Ok(())),
            Ok(false) => {}
            Err(error) => return Ok(Err(error)),
        }
    }
    stage_stack_file(executor, &stack).await?;
    remove_container(executor).await?;
    Ok(match ports_in_use(executor).await {
        Some(port) => Err(format!("Port {port} is already in use on this server.")),
        None => deploy_traefik_stack(executor).await,
    })
}

/// Moves Traefik back to a plain container, the reverse of [`apply_swarm_service`].
pub async fn apply_container_from_swarm(
    server: &Server,
    acme_email: Option<&str>,
    https_enabled: bool,
    http_redirect: bool,
    config_yml: Option<&str>,
) -> Result<String, String> {
    let executor = ServerExecutor::new(server)?;
    let docker = executor.docker(Duration::from_secs(60));
    remove_stack(&docker).await?;
    apply_container(server, acme_email, https_enabled, http_redirect, config_yml).await
}

async fn restore_container(
    server: &Server,
    executor: &ServerExecutor,
    acme_email: Option<&str>,
    https_enabled: bool,
    http_redirect: bool,
    config_yml: Option<&str>,
) -> Result<(), String> {
    remove_stack(&executor.docker(Duration::from_secs(60))).await?;
    apply_container(server, acme_email, https_enabled, http_redirect, config_yml)
        .await
        .map(drop)
}

async fn remove_stack(docker: &DockerCli) -> Result<(), String> {
    match docker.stacks().remove(TRAEFIK_STACK).run().await {
        Ok(_) | Err(ExecError::CommandFailed { .. }) => {}
        Err(error) => return Err(error.to_string()),
    }
    // Swarm releases the host ports a moment after the command returns.
    for _ in 0..30 {
        if docker.services().inspect(TRAEFIK_SERVICE).await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
}

/// Whether the operator marked an edge node, which then also has to hold the proxy.
async fn edge_labelled(docker: &DockerCli, status: &swarm::SwarmStatus) -> bool {
    swarm::nodes(docker, status.node_id.as_deref())
        .await
        .is_ok_and(|nodes| {
            nodes.iter().any(|node| {
                node.role == NodeRole::Manager && node.labels.get(EDGE_NODE_LABEL).is_some_and(|v| v == "true")
            })
        })
}

/// A port 80 or 443 listener left on the host once the old container is gone. `None` when none is
/// found or the host does not allow looking.
async fn ports_in_use(executor: &ServerExecutor) -> Option<u16> {
    // The agent host does not run `ss` as a command, so it reads its own sockets.
    let sockets = executor.typed(StreamKind::ListListeningSockets, async |client| {
        client.list_listening_sockets().await
    });
    if let Some(Ok(list)) = tokio::time::timeout(HOST_TIMEOUT, sockets).await.ok()? {
        return web_port_taken(&list.sockets);
    }
    let builders = executor.builders(Duration::from_secs(20));
    web_port_listening(&OsCli::new(&builders)).await
}

/// The first of the proxy's TCP ports that something already listens on.
fn web_port_taken(sockets: &[ListeningSocket]) -> Option<u16> {
    sockets
        .iter()
        .filter(|socket| socket.protocol == SocketProtocol::Tcp)
        .map(|socket| socket.port)
        .find(|port| matches!(port, 80 | 443))
}

async fn stage_stack_file(executor: &ServerExecutor, content: &str) -> Result<(), String> {
    let path = stack_file(TRAEFIK_STACK);
    let builders = executor.builders(Duration::from_secs(20));
    let cli = OsCli::new(&builders);
    if let Some((dir, _)) = path.rsplit_once('/') {
        cli.dir_api()
            .dir(dir)
            .create()
            .with_parents()
            .run()
            .await
            .map_err(|error| format!("mkdir {dir} failed: {error}"))?;
    }
    cli.file_api()
        .file(&path)
        .write(content)
        .execute()
        .await
        .map(drop)
        .map_err(|error| format!("write {path} failed: {error}"))
}

async fn deploy_traefik_stack(executor: &ServerExecutor) -> Result<(), String> {
    let docker = executor.docker(Duration::from_secs(120));
    docker
        .stacks()
        .deploy(TRAEFIK_STACK)
        .compose_file(stack_file(TRAEFIK_STACK))
        .prune()
        .with_registry_auth()
        .run()
        .await
        .map_err(|error| format!("docker stack deploy failed: {error}"))?;

    wait_for_proxy(&docker, TRAEFIK_SERVICE).await
}

pub async fn lifecycle(server: &Server, action: ProxyLifecycle) -> Result<String, String> {
    let executor = ServerExecutor::new(server)?;
    let docker = executor.docker(Duration::from_secs(30));
    if server.proxy_runtime() == ProxyMode::SwarmService {
        let output = match action {
            ProxyLifecycle::Start => docker.services().scale().service(TRAEFIK_SERVICE, 1).run().await,
            ProxyLifecycle::Stop => docker.services().scale().service(TRAEFIK_SERVICE, 0).run().await,
            ProxyLifecycle::Restart => docker.services().update(TRAEFIK_SERVICE).force().run().await,
        };
        return output.map(|output| output.stdout).map_err(|error| error.to_string());
    }
    let container = docker.container(TRAEFIK_CONTAINER);
    let output = match action {
        ProxyLifecycle::Start => container.start().run().await,
        ProxyLifecycle::Stop => container.stop().run().await,
        ProxyLifecycle::Restart => container.restart().run().await,
    };
    output.map(|output| output.stdout).map_err(|error| error.to_string())
}

pub async fn stream_logs(server: &Server, tail: u32, tx: mpsc::Sender<ExecStreamEvent>) -> Result<(), String> {
    let executor = ServerExecutor::new(server)?;
    let docker = executor.docker(Duration::from_secs(30));
    let status = if server.proxy_runtime() == ProxyMode::SwarmService {
        docker
            .services()
            .logs(TRAEFIK_SERVICE)
            .tail(tail.min(5000).to_string())
            .stream(tx)
            .await
    } else {
        docker
            .container(TRAEFIK_CONTAINER)
            .logs()
            .tail(tail.min(5000) as usize)
            .stream(tx)
            .await
    }
    .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("docker logs exited with {}", status.code().unwrap_or(1)))
    }
}

/// Relabels `openoxide-svc-{id}.yml` / `openoxide-cert-{id}.yml` as `svc-{id}-{name}.yml` so the
/// tree says which record a file belongs to; the on-disk names are untouched.
pub fn label_managed_files(
    nodes: &mut [TraefikFileTreeNode],
    services: &std::collections::HashMap<u64, String>,
    certificates: &std::collections::HashMap<u64, String>,
) {
    for node in nodes {
        label_managed_files(&mut node.children, services, certificates);
        if node.node_type != "file" {
            continue;
        }
        let managed = [
            ("openoxide-svc-", "svc", services),
            ("openoxide-cert-", "cert", certificates),
        ];
        for (prefix, label, names) in managed {
            let Some(id) = node
                .name
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(".yml"))
            else {
                continue;
            };
            if let Some(name) = id.parse::<u64>().ok().and_then(|id| names.get(&id)) {
                node.display_name = format!("{label}-{id}-{}.yml", slug(name));
            }
        }
    }
}

fn slug(name: &str) -> String {
    let slug: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    slug.split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
#[path = "proxy_test.rs"]
mod tests;
