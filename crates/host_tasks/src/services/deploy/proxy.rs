use crate::prelude::*;
use crate::services::deploy::common::{ensure_dir, ensure_network, write_file};
use crate::tasks::deploy::application::{ProxyCheck, ProxyRuntimeCheck};
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::proxy::{ProxyFiles, ProxyService};
use os::docker::core::{Mount, Port};
use os::docker::handles::RestartPolicy;
use os::docker::query::filter::{TaskDesiredState, TaskFilter};
use os::docker::{DockerCli, TaskState};
use os::exec::ExecResult;
use os::file::FileMode;
use serde_json::Value;
use std::time::Duration;

pub(crate) async fn replace_proxy_container(
    name: String,
    image: String,
    network: String,
    ports: Vec<Port>,
    mounts: Vec<Mount>,
    restart: RestartPolicy,
    extra_network: Option<String>,
) -> Result<(), String> {
    let docker = ctx::docker();
    emit::step(format!("Replacing the {} container", name));
    // A missing container is the normal first-run case.
    match docker.container(&name).remove().force().run().await {
        Err(error) if !matches!(error, ExecError::CommandFailed { .. }) => return Err(error.to_string()),
        _ => {}
    }
    let containers = docker.containers();
    let mut run = containers
        .create(&image)
        .detach()
        .name(&name)
        .restart(restart.clone())
        .network(&network);
    for port in &ports {
        run = run.publish(port.clone());
    }
    for mount in &mounts {
        run = run.mount(mount.clone());
    }
    run.run().await.map_err(|error| error.to_string())?;
    if let Some(network) = &extra_network {
        let networks = docker.networks();
        let connect = networks.connect(network, &name);
        connect.run().await.map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The previous version is kept as `<file>.bak`, and the new one is renamed over the target so that
/// the proxy never reads a partial file.
pub(crate) async fn write_route(cli: &OsCli<'_>, dir: &str, file: &str, config: Option<&Secret>) -> Result<(), String> {
    if file.is_empty() || file.starts_with('.') || file.contains('/') {
        return Err(format!("{file:?} is not a route file name."));
    }
    let path = format!("{dir}/{file}");
    let exists = present(cli.file_api().file(path.as_str()).exists().run().await)
        .map_err(|error| format!("Could not inspect {path}: {error}"))?;
    let Some(config) = config else {
        if exists {
            let delete = cli.file_api().file(path.as_str()).delete();
            delete.run().await.map_err(|e| format!("remove {path} failed: {e}"))?;
        }
        return Ok(());
    };
    ensure_dir(cli, dir).await?;
    if exists {
        let current = cli.file_api().file(path.as_str()).read().execute().await;
        if current.is_ok_and(|out| out.status.success() && out.stdout == config.expose()) {
            return Ok(());
        }
        let backup = cli.file(path.as_str()).copy(format!("{path}.bak"));
        let copied = backup.force(false).preserve(true).execute().await;
        copied.map_err(|e| format!("backing up {path} failed: {e}"))?;
    }
    cli.file_api()
        .file(path.as_str())
        .write_stdin()
        .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
        .atomic()
        .execute(config.expose())
        .await
        .map_err(|e| format!("write {path} failed: {e}"))
}

pub(crate) fn present<T>(test: ExecResult<T>) -> ExecResult<bool> {
    match test {
        Ok(_) => Ok(true),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) async fn stage(files: &ProxyFiles) -> Result<(), String> {
    let os = ctx::os();
    let cli = os.cli();
    ensure_network(&cli.docker(), &files.network).await?;
    let dir = &files.dir;
    ensure_dir(&cli, &format!("{dir}/dynamic")).await?;
    ensure_dir(&cli, &format!("{dir}/logs")).await?;
    let middlewares = format!("{dir}/dynamic/middlewares.yml");
    if !exists(&cli, &middlewares).await? {
        write(
            &cli,
            &middlewares,
            &files.default_middlewares,
            FileMode::OwnerReadWriteGroupReadWorldRead,
        )
        .await?;
    }
    let config = format!("{dir}/traefik.yml");
    if exists(&cli, &config).await? {
        let current = cli.file_api().file(config.as_str()).read().execute().await;
        if !current.is_ok_and(|out| out.status.success() && out.stdout == files.config) {
            let backup = cli.file(config.as_str()).copy(format!("{config}.bak"));
            let copied = backup.force(false).preserve(true).execute().await;
            copied.map_err(|e| format!("backing up {config} failed: {e}"))?;
        }
    }
    write(&cli, &config, &files.config, FileMode::OwnerReadWriteGroupReadWorldRead).await?;
    let acme = format!("{dir}/acme.json");
    if !exists(&cli, &acme).await? {
        write(&cli, &acme, "", FileMode::OwnerReadWrite).await?;
    }
    cli.file_api()
        .file(acme.as_str())
        .chmod(FileMode::OwnerReadWrite)
        .run()
        .await
        .map(drop)
        .map_err(|e| format!("chmod {acme} failed: {e}"))
}

pub(crate) async fn exists(cli: &OsCli<'_>, path: &str) -> Result<bool, String> {
    match cli.file_api().file(path).exists().run().await {
        Ok(out) => Ok(out.status.success()),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(format!("Could not inspect {path}: {error}")),
    }
}

pub(crate) async fn write(cli: &OsCli<'_>, path: &str, content: &str, mode: FileMode) -> Result<(), String> {
    cli.file_api()
        .file(path)
        .write_stdin()
        .mode(mode)
        .atomic()
        .execute(content)
        .await
        .map_err(|e| format!("write {path} failed: {e}"))
}

/// Stages the stack file, then replaces the container with the service. The file comes first, so
/// a host that cannot be written to keeps its proxy.
pub(crate) async fn deploy(proxy: &ProxyService) -> Result<(), String> {
    let os = ctx::os();
    let cli = os.cli();
    let docker = cli.docker();
    if let Some((dir, _)) = proxy.file.rsplit_once('/') {
        ensure_dir(&cli, dir).await?;
    }
    write_file(&cli, &proxy.file, &proxy.yaml).await?;
    // A missing container is the normal first-run case.
    match docker.container(&proxy.container).remove().force().run().await {
        Err(error) if !matches!(error, ExecError::CommandFailed { .. }) => return Err(error.to_string()),
        _ => {}
    }
    if let Some(port) = web_port_listening(&cli).await {
        return Err(format!("Port {port} is already in use on this server."));
    }
    docker
        .stacks()
        .deploy(&proxy.stack)
        .compose_file(&proxy.file)
        .prune()
        .with_registry_auth()
        .run()
        .await
        .map_err(|error| format!("docker stack deploy failed: {error}"))?;
    wait_for_proxy(&docker, &proxy.service).await
}

/// Whether `mounts`, one `source destination` line each, give the proxy the files written under
/// `source`. A proxy with no mounts at all is left alone.
pub fn mounts_dir(mounts: &str, source: &str, destination: &str) -> bool {
    mounts.trim().is_empty()
        || mounts.lines().any(|line| {
            line.split_once(' ')
                .is_some_and(|(from, to)| from.ends_with(source) && to == destination)
        })
}

/// Why the proxy would not serve a route just written, or `None` when it will.
pub(crate) async fn attention(cli: &OsCli<'_>, check: &ProxyCheck) -> Option<String> {
    let docker = cli.docker();
    let problem = match &check.runtime {
        ProxyRuntimeCheck::Container {
            name,
            mount_source,
            mount_target,
        } => {
            let format = "{{.State.Status}}\n{{range .Mounts}}{{println .Source .Destination}}{{end}}";
            match docker.containers().inspect_cmd(name).format(format).run().await {
                Ok(out) => {
                    let (status, mounts) = out.stdout.split_once('\n').unwrap_or((out.stdout.as_str(), ""));
                    if status.trim() != "running" {
                        Some("The proxy is not running")
                    } else if !mounts_dir(mounts, mount_source, mount_target) {
                        Some("The proxy reads another directory")
                    } else {
                        None
                    }
                }
                Err(_) => Some("The proxy could not be inspected"),
            }
        }
        ProxyRuntimeCheck::Service { name } => {
            let tasks = docker
                .services()
                .ps(name)
                .filter(TaskFilter::desired_state(TaskDesiredState::Running))
                .run_json()
                .await;
            let running = tasks.is_ok_and(|tasks| tasks.iter().any(|task| task.state() == TaskState::Running));
            (!running).then_some("The proxy service is not running")
        }
    };
    if let Some(problem) = problem {
        return Some(problem.to_string());
    }
    if check.stale_configs.is_empty() {
        return None;
    }
    let current = cli.file_api().file(check.config_path.as_str()).read().execute().await;
    current
        .is_ok_and(|out| out.status.success() && check.stale_configs.contains(&out.stdout))
        .then(|| "The proxy configuration is out of date".to_string())
}

/// A port 80 or 443 listener on the machine. `None` when none is found or looking is not allowed.
pub async fn web_port_listening(cli: &OsCli<'_>) -> Option<u16> {
    let listening = cli.network().listen_ports_detailed().run().await.ok()?.stdout;
    listening
        .lines()
        .filter(|line| line.starts_with("tcp") || line.contains("LISTEN"))
        .filter_map(|line| line.split_whitespace().nth(3))
        .find_map(|local| match local.rsplit_once(':')?.1 {
            "80" => Some(80),
            "443" => Some(443),
            _ => None,
        })
}

/// Waits for the proxy's task to run with 80 and 443 in `host` mode, giving up on a task Swarm
/// rejected or that keeps failing.
pub async fn wait_for_proxy(docker: &DockerCli, service: &str) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..45 {
        let tasks = docker
            .services()
            .ps(service)
            .filter(TaskFilter::desired_state(TaskDesiredState::Running))
            .run_json()
            .await
            .map_err(|error| error.to_string())?;
        if tasks.iter().any(|task| task.state() == TaskState::Running) {
            return host_published(docker, service).await;
        }
        if let Some(task) = tasks
            .iter()
            .find(|task| matches!(task.state(), TaskState::Rejected | TaskState::Failed))
        {
            return Err(format!("Traefik's task did not start: {}", task.error));
        }
        last = tasks
            .first()
            .map(|task| task.current_state.clone())
            .unwrap_or_else(|| "no task scheduled".to_string());
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Err(format!("Traefik's task did not reach Running in time ({last})."))
}

pub(crate) async fn host_published(docker: &DockerCli, service: &str) -> Result<(), String> {
    let service = docker
        .services()
        .inspect(service)
        .await
        .map_err(|error| error.to_string())?;
    assert_host_ports(&service.endpoint.ports)
}

/// Fails unless the published ports are exactly the ones Traefik needs, each in `host` mode. Swarm
/// has accepted the service while binding nothing on hosts where the ports were taken.
pub fn assert_host_ports(ports: &[Value]) -> Result<(), String> {
    for (protocol, port) in [("tcp", 80), ("tcp", 443), ("udp", 443)] {
        let published = ports.iter().find(|entry| {
            entry["Protocol"] == protocol && entry["PublishedPort"] == port && entry["TargetPort"] == port
        });
        match published.map(|entry| entry["PublishMode"].as_str().unwrap_or_default()) {
            Some("host") => {}
            Some(mode) => {
                return Err(format!(
                    "Traefik publishes {port}/{protocol} in `{mode}` mode, not `host`."
                ));
            }
            None => return Err(format!("Traefik does not publish {port}/{protocol}.")),
        }
    }
    Ok(())
}
