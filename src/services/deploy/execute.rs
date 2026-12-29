use std::sync::Arc;
use std::time::Duration;

use laravel::storage;
use os::OsCli;
use os::archive::tar::TarCompression;
use os::docker::DockerCli;
use os::docker::core::Mount;
use os::exec::{CommandExecutor, ExecError};
use os::file::FileMode;
use os::git::types::GitAuth;
use secrecy::ExposeSecret;
use tokio_util::sync::CancellationToken;

use super::archive::{self, ArchiveKind, MAX_ARCHIVE_BYTES};
use super::compose_restore::{self, Access, ComposeUndo, Previous, wait_until_up};
use super::detect;
use super::engine::with_postgres_data;
use super::error::{DeployError, is_transient};
use super::patches;
use super::plan::{ComposePlan, ComposeSource, ContainerPlan, DeployPlan, DropSource, Released, stack_build};
use super::query_insights;
use super::registry::RegistryLogin;
use super::retry;
use super::rollout::{STARTUP_LOG_LINES, Swap, checkout_commit, roll_out, sync_repository};
use super::source::RepositoryAuth;
use super::stack;
use super::stale_network::is_stale_network_error;
use super::stream::{follow, follow_plan};
use super::swarm::execute::SwarmDeploy;
use crate::jobs::deploy_log::DeployLog;
use crate::services::agent::types::TRAEFIK_IMAGE;
use crate::services::proxy::ensure_network;
use crate::services::server::executor::{Route, ServerExecutor};
use crate::services::swarm::{ClusterRoute, PlacementTarget};

const KEY_DIR: &str = "/opt/openoxide/keys";
const MANIFEST_BYTES: u64 = 256 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) async fn ensure_dir(cli: &OsCli<'_>, dir: &str) -> Result<(), String> {
    let out = cli
        .dir_api()
        .dir(dir)
        .create()
        .with_parents()
        .run()
        .await
        .map_err(|e| format!("mkdir failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("mkdir failed: {}", out.stderr));
    }
    Ok(())
}

pub(super) async fn write_remote_file(cli: &OsCli<'_>, path: &str, content: &str) -> Result<(), String> {
    let out = cli
        .file_api()
        .file(path)
        .write(content)
        .execute()
        .await
        .map_err(|e| format!("write {path} failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("write {path} failed: {}", out.stderr));
    }
    Ok(())
}

/// The variables hold secrets: owner-only, and never readable half written.
pub(super) async fn write_env_file(cli: &OsCli<'_>, path: &str, content: &str) -> Result<(), String> {
    cli.file_api()
        .file(path)
        .write_stdin()
        .mode(FileMode::OwnerReadWrite)
        .atomic()
        .execute(content)
        .await
        .map_err(|e| format!("write {path} failed: {e}"))
}

async fn write_mount_files(cli: &OsCli<'_>, container: &ContainerPlan) -> Result<(), String> {
    for (path, content) in &container.options.files {
        if let Some((dir, _)) = path.rsplit_once('/') {
            ensure_dir(cli, dir).await?;
        }
        // World-readable, as the container may not run as root.
        cli.file_api()
            .file(path.as_str())
            .write_stdin()
            .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
            .atomic()
            .execute(content)
            .await
            .map_err(|e| format!("write {path} failed: {e}"))?;
    }
    Ok(())
}

/// A failed pull fails the deployment, as an older image on the host may not be what was asked for.
pub(super) async fn pull_image(docker: &DockerCli, image: &str, log: &mut DeployLog) -> Result<(), String> {
    log.step(format!("Pulling image {image}")).await;
    let images = docker.images();
    let mut delays = retry::delays();
    loop {
        let pull = images.pull(image).cancel_with(CancellationToken::new());
        match follow(log, |sender| pull.stream(sender)).await {
            Ok(()) => return Ok(()),
            Err(error) => match delays.next().filter(|_| is_transient(&error)) {
                Some(delay) => {
                    log.step("Pull was interrupted; trying again").await;
                    tokio::time::sleep(delay).await;
                }
                None => return Err(DeployError::Pull(error).into()),
            },
        }
    }
}

/// Puts the provider's SSH key, if that is how it authenticates, on the host and returns what git
/// needs to use it. The key has a name of its own, and `swap` removes it when the deployment ends.
pub(super) async fn git_auth(
    cli: &OsCli<'_>,
    executor: &CommandExecutor,
    auth: Option<&RepositoryAuth>,
    swap: &Swap,
) -> Result<Option<GitAuth>, String> {
    Ok(match auth {
        None => None,
        Some(RepositoryAuth::Token { token, .. }) => Some(GitAuth::Token(token.expose_secret().to_string())),
        Some(RepositoryAuth::SshKey { provider_id: id, key })
        | Some(RepositoryAuth::ServiceKey { key_id: id, key }) => {
            ensure_dir(cli, KEY_DIR).await?;
            let kind = match auth {
                Some(RepositoryAuth::ServiceKey { .. }) => "git-key",
                _ => "git",
            };
            let path = format!("{KEY_DIR}/{kind}-{id}-{}", uuid::Uuid::new_v4().simple());
            swap.keep_key(executor, &path);
            cli.file_api()
                .file(path.as_str())
                .write_stdin()
                .mode(FileMode::OwnerReadWrite)
                .execute(format!("{}\n", key.expose_secret().trim_end()))
                .await
                .map_err(|e| format!("writing the deploy key failed: {e}"))?;
            Some(GitAuth::SshKey(path))
        }
    })
}

fn repository_url<'a>(configured: &'a str, auth: Option<&'a RepositoryAuth>) -> &'a str {
    match auth {
        // A token cannot authenticate an SSH remote, so the HTTPS form is fetched instead.
        Some(RepositoryAuth::Token { url, .. }) => url,
        _ => configured,
    }
}

/// Replaces `dir` with the contents of the uploaded archive. The archive is checked again here and
/// repacked, that clean copy is sent to the host over the server's own link (agent upload, or SSH), and the copy sent is removed
/// whether or not it unpacked.
async fn unpack_drop(
    cli: &OsCli<'_>,
    uploader: &ServerExecutor,
    dir: &str,
    source: &DropSource,
    log: &mut DeployLog,
) -> Result<(), String> {
    let bytes = storage::get_with_limit(&source.archive, MAX_ARCHIVE_BYTES as u64)
        .await
        .map_err(|e| format!("The uploaded archive could not be read. Upload it again. ({e})"))?;
    let bytes = tokio::task::spawn_blocking(move || archive::repack(&bytes))
        .await
        .map_err(|e| format!("Checking the archive failed: {e}"))??;

    log.step(format!("Unpacking the uploaded archive into {dir}")).await;
    cli.dir_api()
        .dir(dir)
        .delete()
        .run()
        .await
        .map_err(|e| format!("Clearing {dir} failed: {e}"))?;
    ensure_dir(cli, dir).await?;

    let remote = format!("{dir}.upload.{}", ArchiveKind::TarGz.extension());
    let unpacked = async {
        uploader
            .upload(&remote, bytes)
            .await
            .map_err(|e| format!("Uploading the archive failed: {e}"))?;
        cli.archive(remote.as_str())
            .tar()
            .compression(TarCompression::Gzip)
            .extract_to(dir)
            .run()
            .await
            .map(drop)
            .map_err(|e| format!("Unpacking the archive failed: {e}"))
    }
    .await;
    // Nothing more can be done about a leftover copy, and the result that matters is the unpacking.
    let _ = cli.file_api().file(remote.as_str()).delete().run().await;
    unpacked
}

/// A repository's compose file may read `.env` from its own directory, so the service's variables go
/// there too. A committed `.env` survives when the service has none.
async fn write_adjacent_env(cli: &OsCli<'_>, compose: &ComposePlan) -> Result<(), String> {
    let Some((dir, _)) = compose.file.rsplit_once('/') else {
        return Ok(());
    };
    let path = format!("{dir}/.env");
    if compose.env_file.trim().is_empty() {
        match cli.file_api().file(path.as_str()).exists().run().await {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(_) | Err(ExecError::CommandFailed { .. }) => {}
            Err(error) => return Err(format!("Could not inspect {path}: {error}")),
        }
    }
    write_remote_file(cli, &path, &compose.env_file).await
}

async fn warn_overwritten_env(compose: &ComposePlan, checkout: &str, log: &mut DeployLog) {
    if compose.env_file.trim().is_empty() {
        return;
    }
    let Some((dir, _)) = compose.file.rsplit_once('/') else {
        return;
    };
    let env = format!("{dir}/.env");
    let patched = |path: &str| format!("{checkout}/{path}") == env;
    if compose.patches.apply.iter().any(|patch| patched(patch.path.as_str())) {
        log.step("Warning: the .env patch beside the compose file is replaced by the service's variables")
            .await;
    }
}

async fn report_compose(docker: &DockerCli, plan: &ComposePlan, log: &mut DeployLog) {
    log.step("Service status").await;
    let compose = docker.compose();
    let ps = compose
        .ps()
        .project(&plan.project)
        .file(&plan.file)
        .env_file(&plan.env_path);
    match ps.all().run().await {
        Ok(out) => log.output(&out.stdout),
        Err(error) => log.output(&format!("Could not read service status: {error}")),
    }

    log.step(format!("Service logs (last {STARTUP_LOG_LINES} lines each)"))
        .await;
    let logs = compose
        .logs_all()
        .project(&plan.project)
        .file(&plan.file)
        .env_file(&plan.env_path)
        .no_color()
        .tail(STARTUP_LOG_LINES);
    match logs.output().await {
        Ok(out) => {
            log.output(&out.stdout);
            log.output(&out.stderr);
        }
        Err(error) => log.output(&format!("Could not read service logs: {error}")),
    }
}

pub(super) async fn compose_up(
    docker: &DockerCli,
    compose: &ComposePlan,
    pull: bool,
    log: &mut DeployLog,
) -> Result<(), String> {
    let compose_cli = docker.compose();
    if compose.command.is_empty() {
        log.step("Running docker compose up").await;
        let cancel = CancellationToken::new();
        let up = || {
            let mut up = compose_cli
                .up()
                .project(&compose.project)
                .file(&compose.file)
                .env_file(&compose.env_path)
                .detach()
                .remove_orphans()
                .cancel_with(cancel.clone());
            // Images built from the repository would otherwise be reused from the last commit.
            if matches!(compose.source, ComposeSource::Git { .. }) {
                up = up.build();
            }
            if pull {
                up = up.pull_always();
            }
            up
        };
        match follow(log, |sender| up().stream(sender)).await {
            Err(ExecError::CommandFailed { stderr, .. }) if is_stale_network_error(&stderr) => {
                log.step("Containers are attached to a deleted network; removing them (volumes are kept)")
                    .await;
                compose_cli
                    .down()
                    .project(&compose.project)
                    .file(&compose.file)
                    .env_file(&compose.env_path)
                    .remove_orphans()
                    .run()
                    .await
                    .map_err(|e| format!("docker compose down failed: {e}"))?;
                log.step("Running docker compose up again").await;
                follow(log, |sender| up().stream(sender))
                    .await
                    .map_err(|e| format!("docker compose up failed: {e}"))?;
            }
            result => result.map_err(|e| format!("docker compose up failed: {e}"))?,
        }
    } else {
        log.step(format!(
            "Running custom command: docker compose {}",
            compose.command.join(" ")
        ))
        .await;
        let out = compose_cli
            .custom(compose.command.iter().cloned())
            .project(&compose.project)
            .file(&compose.file)
            .env_file(&compose.env_path)
            .run()
            .await
            .map_err(|e| format!("docker compose command failed: {e}"))?;
        log.output(&out.stdout);
        log.output(&out.stderr);
    }

    let up = wait_until_up(docker, compose, log).await;
    report_compose(docker, compose, log).await;
    up?;
    log.step("Compose stack started").await;
    Ok(())
}

fn ready_summary(plan: &ContainerPlan) -> String {
    let Some(publish) = &plan.publish else {
        return format!("Ready: {} is up, no host port published", plan.name);
    };
    let host = publish.host_ip.unwrap_or("0.0.0.0");
    format!(
        "Ready: {} is up, {host}:{} -> container port {}",
        plan.name, publish.host, publish.container
    )
}

pub(crate) async fn registry_sign_in(
    registry: &RegistryLogin,
    executor: &CommandExecutor,
    log: &mut DeployLog,
) -> Result<(), String> {
    log.step(format!("Signing in to registry {}", registry.host)).await;
    docker_login(registry, executor).await
}

pub(crate) async fn docker_login(registry: &RegistryLogin, executor: &CommandExecutor) -> Result<(), String> {
    let cli = OsCli::new(executor);
    let docker = cli.docker();
    let system = docker.system();
    retry::transient(|| {
        // Docker Hub is the CLI's default and rejects its own host name here.
        let mut login = system.login().username(&registry.username).password(&registry.password);
        if registry.host != "docker.io" {
            login = login.registry(&registry.host);
        }
        login.run()
    })
    .await
    .map_err(DeployError::Login)?;
    Ok(())
}

/// Fetches an application's source and builds its image on this host; shared by standalone and
/// Swarm deploys, which differ only in how the image is then run.
pub(super) async fn fetch_and_build(
    plan: &DeployPlan,
    cli: &OsCli<'_>,
    executor: &CommandExecutor,
    auth: Option<&RepositoryAuth>,
    uploader: &ServerExecutor,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let DeployPlan::App {
        dir,
        repo_url,
        branch,
        submodules,
        drop,
        build,
        builder,
        notes,
        container,
        patches: patch_set,
        ..
    } = plan
    else {
        return Ok(());
    };
    if let Some(source) = drop {
        unpack_drop(cli, uploader, dir, source, log).await?;
    } else {
        log.step(format!("Fetching branch {branch} into {dir}")).await;
        let git_auth = git_auth(cli, executor, auth, swap).await?;
        let url = repository_url(repo_url, auth);
        sync_repository(
            cli,
            dir,
            url,
            branch,
            *submodules,
            git_auth.as_ref(),
            false,
            &patch_set.written_before,
            log,
        )
        .await?;
        patches::apply(cli, dir, patch_set, log).await?;
    }

    log.step(format!("Building image {} with {builder}", container.image))
        .await;
    for note in notes {
        log.output(note);
    }
    // Cancelling a deployment drops this future, which stops the command.
    follow_plan(build, executor, log)
        .await
        .map_err(|e| format!("{builder} build failed: {e}"))
}

/// Puts the compose file, variables and config files of this deployment on the host.
async fn prepare_compose(
    compose: &ComposePlan,
    cli: &OsCli<'_>,
    access: &Access<'_>,
    log: &mut DeployLog,
) -> Result<(), String> {
    let auth = access.auth;
    ensure_dir(cli, &compose.dir).await?;
    write_env_file(cli, &compose.env_path, &compose.env_file).await?;
    match &compose.source {
        ComposeSource::Raw { yaml } => {
            log.step(format!("Writing docker-compose.yml and .env to {}", compose.dir))
                .await;
            write_remote_file(cli, &compose.file, yaml).await?;
        }
        ComposeSource::Git {
            repo_url,
            branch,
            checkout,
            submodules,
        } => {
            log.step(format!("Fetching branch {branch} into {checkout}")).await;
            let git_auth = git_auth(cli, access.executor, auth, access.swap).await?;
            let url = repository_url(repo_url, auth);
            sync_repository(
                cli,
                checkout,
                url,
                branch,
                *submodules,
                git_auth.as_ref(),
                true,
                &compose.patches.written_before,
                log,
            )
            .await?;
            if let Some(revision) = &compose.revision {
                log.step(format!("Checking out commit {revision}")).await;
                checkout_commit(cli, checkout, branch, revision, *submodules, git_auth.as_ref(), log).await?;
            }
            patches::apply(cli, checkout, &compose.patches, log).await?;
            warn_overwritten_env(compose, checkout, log).await;
            write_adjacent_env(cli, compose).await?;
        }
    }

    if !compose.files.is_empty() {
        let files = format!("{}/files", compose.dir);
        log.step(format!("Writing config files to {files}")).await;
        ensure_dir(cli, &files).await?;
        for (name, content) in &compose.files {
            write_remote_file(cli, &format!("{files}/{name}"), content).await?;
        }
    }

    Ok(())
}

/// The text of the compose file the stack deploys.
async fn stack_yaml(compose: &ComposePlan, cli: &OsCli<'_>, uploader: &ServerExecutor) -> Result<String, String> {
    match &compose.source {
        ComposeSource::Raw { yaml } => Ok(yaml.clone()),
        ComposeSource::Git { .. } => {
            let dir = compose
                .file
                .rsplit_once('/')
                .map_or(compose.dir.as_str(), |(dir, _)| dir);
            read_remote_file(uploader, cli, dir, &compose.file)
                .await?
                .ok_or_else(|| format!("{} could not be read.", compose.file))
        }
    }
}

/// `docker stack deploy` ignores `build:`, so those images are built (and pushed, when the service
/// has a registry) first. Returns the compose file that names them.
async fn push_image(docker: &DockerCli, image: &str) -> Result<String, String> {
    let images = docker.images();
    let out = retry::transient(|| images.push(image).run())
        .await
        .map_err(DeployError::Push)?;
    Ok(out.stdout)
}

async fn build_stack_images(
    compose: &ComposePlan,
    yaml: &str,
    docker: &DockerCli,
    cli: &OsCli<'_>,
    on_cluster: bool,
    log: &mut DeployLog,
) -> Result<Option<String>, String> {
    let repo = compose.push_repo.clone().unwrap_or_else(|| compose.image_repo());
    let Some(build) = stack_build(yaml, &repo, compose.release)? else {
        return Ok(None);
    };
    if on_cluster && compose.push_repo.is_none() {
        stack::require_single_node(docker).await?;
    }
    let path = format!("{}/openoxide-build.yml", compose.dir);
    write_remote_file(cli, &path, &build.yaml).await?;

    let names: Vec<&str> = build.images.iter().map(|(name, _)| name.as_str()).collect();
    log.step(format!("Building images for {}", names.join(", "))).await;
    let cancel = CancellationToken::new();
    let compose_cli = docker.compose();
    follow(log, |sender| {
        // Each `file` goes ahead of the last, and the first on the command line anchors build paths.
        let mut command = compose_cli
            .build()
            .project(&compose.project)
            .env_file(&compose.env_path)
            .file(&path)
            .file(&compose.file)
            .cancel_with(cancel.clone());
        if compose.pull {
            command = command.pull();
        }
        command.stream(sender)
    })
    .await
    .map_err(|e| format!("docker compose build failed: {e}"))?;

    if compose.push_repo.is_some() {
        for (_, image) in &build.images {
            log.step(format!("Pushing {image} so every node can pull it")).await;
            log.output(&push_image(docker, image).await?);
        }
    }
    Ok(Some(path))
}

/// Writes the file that places a stack's unconstrained services on the target node.
async fn write_stack_placement(
    compose: &ComposePlan,
    yaml: &str,
    cli: &OsCli<'_>,
    node_id: &str,
    log: &mut DeployLog,
) -> Result<Option<String>, String> {
    let Some((content, names)) = stack::placement_override(yaml, node_id)? else {
        return Ok(None);
    };
    let path = format!("{}/openoxide-placement.yml", compose.dir);
    log.step(format!("Placing {} on the target node", names.join(", ")))
        .await;
    write_remote_file(cli, &path, &content).await?;
    Ok(Some(path))
}

/// Logs as it goes, so a failed step still shows what ran before it.
pub(crate) async fn execute(
    plan: &DeployPlan,
    executor: &CommandExecutor,
    auth: Option<&RepositoryAuth>,
    swap: &Swap,
    uploader: &ServerExecutor,
    cluster: Option<&ClusterRoute>,
    log: &mut DeployLog,
) -> Result<(), String> {
    let cli = OsCli::new(executor);
    let docker = cli.docker();

    match plan {
        DeployPlan::App { container, .. } => {
            fetch_and_build(plan, &cli, executor, auth, uploader, swap, log).await?;
            ensure_network(&docker).await?;
            write_mount_files(&cli, container).await?;
            roll_out(&docker, container, swap, log).await?;
            log.step(ready_summary(container)).await;
        }
        DeployPlan::Compose(compose) => {
            let cluster = cluster.filter(|_| compose.stack);
            if let Some(cluster) = cluster {
                stack::preflight(&docker, cluster, log).await?;
            }
            let access = Access { executor, auth, swap };
            // Read before anything is overwritten.
            let previous = match compose_restore::snapshot(&cli, &docker, uploader, compose).await {
                Ok(previous) => previous,
                Err(error) => {
                    log.step(format!("Warning: {error} This deployment cannot be rolled back."))
                        .await;
                    Previous::Unknown
                }
            };
            let previous = Arc::new(previous);
            let undo = |started| {
                (!compose.stack).then(|| ComposeUndo {
                    previous: previous.clone(),
                    started,
                })
            };
            swap.set_compose(undo(false));
            if let Err(error) = prepare_compose(compose, &cli, &access, log).await {
                if let Previous::Healthy(previous) = &*previous {
                    previous.write_back(&cli, compose, &access, log).await?;
                }
                swap.set_compose(None);
                return Err(error);
            }

            if compose.stack {
                let yaml = stack_yaml(compose, &cli, uploader).await?;
                let built = build_stack_images(compose, &yaml, &docker, &cli, cluster.is_some(), log).await?;
                let placement = match cluster.map(|cluster| &cluster.target) {
                    Some(PlacementTarget::Node { node_id, .. }) => {
                        write_stack_placement(compose, &yaml, &cli, node_id, log).await?
                    }
                    _ => None,
                };
                let overrides: Vec<String> = built.into_iter().chain(placement).collect();
                stack::deploy(&docker, compose, &overrides, log).await?;
            } else {
                swap.set_compose(undo(true));
                stack::remove_previous(&docker, &compose.project, log).await?;
                if let Err(error) = compose_up(&docker, compose, compose.pull, log).await {
                    let message =
                        compose_restore::restore(&previous, &cli, &docker, compose, &access, error, log).await;
                    swap.set_compose(None);
                    return Err(message);
                }
                swap.set_compose(None);
            }
        }
        DeployPlan::Image { container } => {
            ensure_network(&docker).await?;
            // Pulled before the rollout so the old container keeps serving during the download.
            pull_image(&docker, &container.image, log).await?;
            write_mount_files(&cli, container).await?;
            roll_out(&docker, container, swap, log).await?;
            log.step(ready_summary(container)).await;
        }
        DeployPlan::Release { container } => {
            log.step(format!("Rolling back to image {}", container.image)).await;
            retry::transient(|| async { docker.image(&container.image).inspect().await })
                .await
                .map_err(DeployError::ImageGone)?;
            ensure_network(&docker).await?;
            write_mount_files(&cli, container).await?;
            roll_out(&docker, container, swap, log).await?;
            log.step(ready_summary(container)).await;
        }
        DeployPlan::Database {
            data_dir,
            postgres,
            container,
        } => {
            log.step(format!("Preparing data directory {data_dir}")).await;
            ensure_dir(&cli, data_dir).await?;
            ensure_network(&docker).await?;
            // Pulled before the rollout so the old container keeps serving during the download.
            pull_image(&docker, &container.image, log).await?;
            let located;
            let container = if *postgres {
                located = with_postgres_data(&docker, container).await?;
                &located
            } else {
                container
            };
            write_mount_files(&cli, container).await?;
            roll_out(&docker, container, swap, log).await?;
            if *postgres {
                query_insights::enable_statements(&docker, &container.name, &container.env, log).await;
            }
            log.step(ready_summary(container)).await;
        }
    }

    Ok(())
}

pub(super) async fn head_commit(cli: &OsCli<'_>, dir: &str) -> Option<String> {
    let head = Clone::clone(&cli.git()).with_repository(dir).rev_parse("HEAD").await;
    head.ok().filter(|sha| !sha.is_empty())
}

/// The runtime named by the manifest files at the top of `dir`; unreadable files count as absent.
pub(super) async fn detect_runtime_in(server: &ServerExecutor, cli: &OsCli<'_>, dir: &str) -> Option<String> {
    let mut manifests = Vec::new();
    for name in detect::MANIFESTS {
        if let Some(content) = read_manifest(server, cli, dir, name).await {
            manifests.push((name.to_string(), content));
        }
    }
    detect::detect_runtime(&manifests).map(str::to_string)
}

async fn read_manifest(server: &ServerExecutor, cli: &OsCli<'_>, dir: &str, name: &str) -> Option<String> {
    read_remote_file(server, cli, dir, &format!("{dir}/{name}"))
        .await
        .ok()
        .flatten()
}

/// `None` when the file is missing or unreadable, an error when it is too large to read whole, as a
/// cut copy must never be used. `dir` must contain `path`.
pub(super) async fn read_remote_file(
    server: &ServerExecutor,
    cli: &OsCli<'_>,
    dir: &str,
    path: &str,
) -> Result<Option<String>, String> {
    // One byte more than allowed tells a file at the limit from one that was cut.
    let read = cli.file_api().file(path).read().max_bytes(MANIFEST_BYTES + 1);
    let out = match server.route() {
        Route::Ssh => read.execute().await,
        // The agent host only runs allow-listed programs, so the file is read in a throwaway container.
        Route::Agent => {
            let (program, args) = read.command();
            server
                .docker(MANIFEST_TIMEOUT)
                .containers()
                .create(TRAEFIK_IMAGE)
                .rm()
                .entrypoint([program])
                .mount(Mount::bind_ro(dir, dir))
                .command(args)
                .run()
                .await
        }
    };
    let content = out.ok().filter(|out| out.status.success()).map(|out| out.stdout);
    if content
        .as_ref()
        .is_some_and(|content| content.len() as u64 > MANIFEST_BYTES)
    {
        return Err(format!("{path} is larger than {} KiB.", MANIFEST_BYTES / 1024));
    }
    Ok(content)
}

/// Deploys a plan that carries a [`SwarmPlan`] and returns what it released; the Swarm sibling of
/// [`execute`] followed by [`released`].
pub(crate) async fn execute_swarm(deploy: &SwarmDeploy<'_>, log: &mut DeployLog) -> Result<Released, String> {
    super::swarm::execute::deploy(deploy, log).await
}

/// Read after a successful `execute`. Anything that cannot be read only disables rollback.
pub(crate) async fn released(plan: &DeployPlan, executor: &CommandExecutor, server: &ServerExecutor) -> Released {
    let cli = OsCli::new(executor);
    let mut release = Released::default();
    match plan {
        DeployPlan::App {
            dir,
            source_dir,
            container,
            ..
        } => {
            release.image_ref = Some(container.image.clone());
            release.commit_sha = head_commit(&cli, dir).await;
            release.runtime = detect_runtime_in(server, &cli, source_dir).await;
        }
        // A tag can move, so the image the container actually runs is kept.
        DeployPlan::Image { container } => {
            let image = cli
                .docker()
                .containers()
                .inspect_cmd(&container.name)
                .format("{{.Image}}")
                .run()
                .await;
            release.image_ref = image
                .ok()
                .map(|out| out.stdout.trim().to_string())
                .filter(|id| !id.is_empty());
        }
        DeployPlan::Release { container } => release.image_ref = Some(container.image.clone()),
        DeployPlan::Compose(compose) => match &compose.source {
            ComposeSource::Raw { yaml } => release.compose_snapshot = Some(yaml.clone()),
            ComposeSource::Git { checkout, .. } => release.commit_sha = head_commit(&cli, checkout).await,
        },
        DeployPlan::Database { .. } => {}
    }
    release
}
