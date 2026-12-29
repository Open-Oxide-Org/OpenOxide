use std::sync::Arc;
use std::time::Duration;

use host_tasks::{
    ComposeFiles, ComposeUp, ContainerSpec, DeployError, ImageSource, PullImage, RegistrySignIn, RolloutContainer,
    Secret, ensure_dir, retry,
};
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
use super::compose_restore::{self, Access, ComposeUndo, Previous};
use super::detect;
use super::patches;
use super::plan::{ComposePlan, ComposeSource, ContainerPlan, DeployPlan, DropSource, Released, stack_build};
use super::registry::RegistryLogin;
use super::rollout::{Swap, checkout_commit, sync_repository};
use super::rollout_task;
use super::source::RepositoryAuth;
use super::stack;
use super::stream::{follow, follow_plan};
use super::swarm::execute::SwarmDeploy;
use crate::config::timeouts::Timeouts;
use crate::jobs::deploy_log::DeployLog;
use crate::services::agent::types::{TRAEFIK_IMAGE, TRAEFIK_NETWORK};
use crate::services::server::executor::{Route, ServerExecutor};
use crate::services::server::host_files;
use crate::services::swarm::{ClusterRoute, PlacementTarget};

const KEY_DIR: &str = "/opt/openoxide/keys";
const MANIFEST_BYTES: u64 = 256 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);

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

pub(super) async fn pull_image(executor: &CommandExecutor, image: &str, log: &mut DeployLog) -> Result<(), String> {
    let task = PullImage {
        image: image.to_string(),
    };
    rollout_task::here(executor, task, log).await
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

/// `docker compose up` and the wait for its containers, run on the host when its agent can.
pub(super) async fn compose_up(
    access: &Access<'_>,
    compose: &ComposePlan,
    pull: bool,
    log: &mut DeployLog,
) -> Result<(), String> {
    let task = ComposeUp {
        files: ComposeFiles {
            project: compose.project.clone(),
            file: compose.file.clone(),
            env_path: compose.env_path.clone(),
        },
        custom: compose.command.clone(),
        build: matches!(compose.source, ComposeSource::Git { .. }),
        pull,
        ready_cap_secs: laravel::config().section::<Timeouts>().deploy_secs,
    };
    rollout_task::hand_over(access.link, access.executor, task, access.swap, log).await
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
    let docker = OsCli::new(executor).docker();
    host_tasks::docker_login(&docker, &registry.host, &registry.username, registry.password.expose()).await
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

/// Hands the built or chosen image to the task that runs it, on the host when its agent can.
async fn rollout(
    plan: &ContainerPlan,
    source: ImageSource,
    registry: Option<&RegistryLogin>,
    link: &ServerExecutor,
    executor: &CommandExecutor,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let config = laravel::config();
    let timeouts = config.section::<Timeouts>();
    let task = RolloutContainer {
        container: spec(plan),
        source,
        registry: registry.map(|registry| RegistrySignIn {
            host: registry.host.clone(),
            username: registry.username.clone(),
            password: Secret::new(registry.password.expose()),
        }),
        proxy_network: TRAEFIK_NETWORK.to_string(),
        ready_cap_secs: timeouts.deploy_secs,
        restore_secs: timeouts.restore_secs,
    };
    rollout_task::run(link, executor, task, swap, log).await
}

fn spec(plan: &ContainerPlan) -> ContainerSpec {
    ContainerSpec {
        name: plan.name.clone(),
        service_id: plan.service_id,
        image: plan.image.clone(),
        env: plan.env.clone(),
        publish: plan.publish.as_ref().map(|publish| host_tasks::Publish {
            host_ip: publish.host_ip.map(str::to_string),
            host: publish.host,
            container: publish.container,
        }),
        network: plan.network.map(str::to_string),
        mount: plan.mount.clone(),
        entrypoint: plan.entrypoint.map(str::to_string),
        command: plan.command.clone(),
        memory: plan.memory,
        cpus: plan.cpus,
        options: plan.options.clone(),
    }
}

/// Whether [`execute`] signs in to the registry itself, as part of the task that pulls.
pub(crate) fn signs_in_on_rollout(plan: &DeployPlan) -> bool {
    matches!(
        plan,
        DeployPlan::Image { .. } | DeployPlan::Release { .. } | DeployPlan::Database { .. }
    )
}

/// Logs as it goes, so a failed step still shows what ran before it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute(
    plan: &DeployPlan,
    executor: &CommandExecutor,
    auth: Option<&RepositoryAuth>,
    swap: &Swap,
    uploader: &ServerExecutor,
    cluster: Option<&ClusterRoute>,
    registry: Option<&RegistryLogin>,
    log: &mut DeployLog,
) -> Result<(), String> {
    let cli = OsCli::new(executor);
    let docker = cli.docker();

    match plan {
        DeployPlan::App { container, .. } => {
            fetch_and_build(plan, &cli, executor, auth, uploader, swap, log).await?;
            rollout(container, ImageSource::Built, None, uploader, executor, swap, log).await?;
        }
        DeployPlan::Compose(compose) => {
            let cluster = cluster.filter(|_| compose.stack);
            if let Some(cluster) = cluster {
                stack::preflight(&docker, cluster, log).await?;
            }
            let access = Access {
                link: uploader,
                executor,
                auth,
                swap,
            };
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
                stack::deploy(uploader, executor, compose, &overrides, swap, log).await?;
            } else {
                swap.set_compose(undo(true));
                stack::remove_previous(&docker, &compose.project, log).await?;
                if let Err(error) = compose_up(&access, compose, compose.pull, log).await {
                    let message = compose_restore::restore(&previous, &cli, compose, &access, error, log).await;
                    swap.set_compose(None);
                    return Err(message);
                }
                swap.set_compose(None);
            }
        }
        DeployPlan::Image { container } => {
            rollout(container, ImageSource::Pulled, registry, uploader, executor, swap, log).await?;
        }
        DeployPlan::Release { container } => {
            rollout(container, ImageSource::Kept, registry, uploader, executor, swap, log).await?;
        }
        DeployPlan::Database {
            data_dir,
            postgres,
            container,
        } => {
            let source = ImageSource::Database {
                data_dir: data_dir.clone(),
                postgres: *postgres,
            };
            rollout(container, source, registry, uploader, executor, swap, log).await?;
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
    let manifests = match read_manifests(server, dir).await {
        Some(manifests) => manifests,
        None => {
            let mut manifests = Vec::new();
            for name in detect::MANIFESTS {
                if let Some(content) = read_manifest(server, cli, dir, name).await {
                    manifests.push((name.to_string(), content));
                }
            }
            manifests
        }
    };
    detect::detect_runtime(&manifests).map(str::to_string)
}

/// Every manifest in one call to the host; `None` when it cannot take it.
async fn read_manifests(server: &ServerExecutor, dir: &str) -> Option<Vec<(String, String)>> {
    let reads = detect::MANIFESTS
        .iter()
        .map(|name| host_files::whole(name, MANIFEST_BYTES + 1))
        .collect();
    let content = host_files::read(server, dir, reads).await?.ok()?;
    Some(
        detect::MANIFESTS
            .iter()
            .zip(content.entries())
            .filter(|(_, (info, _))| info.found && info.size <= MANIFEST_BYTES)
            .map(|(name, (_, bytes))| (name.to_string(), String::from_utf8_lossy(bytes).into_owned()))
            .collect(),
    )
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
    let too_large = || format!("{path} is larger than {} KiB.", MANIFEST_BYTES / 1024);
    if let Some(relative) = path.strip_prefix(dir).and_then(|rest| rest.strip_prefix('/'))
        && let Some(content) =
            host_files::read(server, dir, vec![host_files::whole(relative, MANIFEST_BYTES + 1)]).await
    {
        // As over a command, a file that cannot be read counts as missing.
        let Ok(content) = content else {
            return Ok(None);
        };
        return match content.entries().next() {
            Some((info, _)) if info.size > MANIFEST_BYTES => Err(too_large()),
            Some((info, bytes)) if info.found => Ok(Some(String::from_utf8_lossy(bytes).into_owned())),
            _ => Ok(None),
        };
    }
    // One byte more than allowed tells a file at the limit from one that was cut.
    let read = cli.file_api().file(path).read().max_bytes(MANIFEST_BYTES + 1);
    let out = match server.route() {
        Route::Ssh => read.execute().await,
        // An agent without the file calls only runs allow-listed programs, so the file is read in a
        // throwaway container.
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
        return Err(too_large());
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
