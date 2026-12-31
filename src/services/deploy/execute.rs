use std::sync::Arc;
use std::time::Duration;

use host_tasks::{
    AppSource, BuildApplication, BuildRecipe, BuildStackImages, Checkout, ComposeFiles, ComposeInput, ComposeRelease,
    ComposeUp, ContainerSpec, ImageSource, PrepareCompose, PrepareDirectories, PullImage, RegistrySignIn,
    RemovePreviousStack, RepositoryKey, RolloutContainer, Secret, SignInRegistry, StackImages, WriteComposeOverride,
    head_commit,
};
use laravel::storage;
use os::OsCli;
use os::docker::core::Mount;
use os::exec::CommandExecutor;
use secrecy::ExposeSecret;

use super::archive::{self, ArchiveKind, MAX_ARCHIVE_BYTES};
use super::compose_restore::{self, Access, ComposeUndo, Previous};
use super::detect;
use super::patches::{PatchPath, PlannedPatch};
use super::plan::{ComposePlan, ComposeSource, ContainerPlan, DeployPlan, DropSource, Released, stack_build};
use super::registry::RegistryLogin;
use super::rollout::Swap;
use super::rollout_task;
use super::source::RepositoryAuth;
use super::stack;
use super::swarm::execute::SwarmDeploy;
use crate::config::timeouts::Timeouts;
use crate::jobs::deploy_log::DeployLog;
use crate::services::agent::types::{TRAEFIK_IMAGE, TRAEFIK_NETWORK};
use crate::services::server::executor::{Route, ServerExecutor};
use crate::services::server::host_files;
use crate::services::swarm::{ClusterRoute, PlacementTarget};

const KEY_DIR: &str = "/opt/openoxide/keys";
pub(super) const MANIFEST_BYTES: u64 = 256 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) async fn pull_image(
    link: &ServerExecutor,
    executor: &CommandExecutor,
    image: &str,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let task = PullImage {
        image: image.to_string(),
    };
    rollout_task::step(link, executor, task, swap, log).await
}

/// What git on the host authenticates with. An SSH key gets a name of its own there, and `swap`
/// removes it when the deployment ends.
pub(super) fn repository_key(
    executor: &CommandExecutor,
    auth: Option<&RepositoryAuth>,
    swap: &Swap,
) -> Option<RepositoryKey> {
    let (kind, id, key) = match auth? {
        RepositoryAuth::Token { token, .. } => {
            return Some(RepositoryKey::Token {
                token: Secret::new(token.expose_secret()),
            });
        }
        RepositoryAuth::SshKey { provider_id, key } => ("git", provider_id, key),
        RepositoryAuth::ServiceKey { key_id, key } => ("git-key", key_id, key),
    };
    let path = format!("{KEY_DIR}/{kind}-{id}-{}", uuid::Uuid::new_v4().simple());
    swap.keep_key(executor, &path);
    Some(RepositoryKey::SshKey {
        path,
        key: Secret::new(key.expose_secret()),
    })
}

fn repository_url<'a>(configured: &'a str, auth: Option<&'a RepositoryAuth>) -> &'a str {
    match auth {
        // A token cannot authenticate an SSH remote, so the HTTPS form is fetched instead.
        Some(RepositoryAuth::Token { url, .. }) => url,
        _ => configured,
    }
}

/// Sends the uploaded archive beside `dir` on the host, which unpacks it there. It is checked again
/// here and repacked, and that clean copy is sent over the server's own link (agent upload, or SSH).
pub(super) async fn upload_drop(
    link: &ServerExecutor,
    executor: &CommandExecutor,
    dir: &str,
    source: &DropSource,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<AppSource, String> {
    let bytes = storage::get_with_limit(&source.archive, MAX_ARCHIVE_BYTES as u64)
        .await
        .map_err(|e| format!("The uploaded archive could not be read. Upload it again. ({e})"))?;
    let bytes = tokio::task::spawn_blocking(move || archive::repack(&bytes))
        .await
        .map_err(|e| format!("Checking the archive failed: {e}"))??;

    log.step(format!("Unpacking the uploaded archive into {dir}")).await;
    // An upload over the agent's link makes the directory it lands in.
    if link.route() != Route::Agent || link.agent_client().await.is_none() {
        let prepare = PrepareDirectories {
            dirs: vec![dir.to_string()],
        };
        rollout_task::step(link, executor, prepare, swap, log).await?;
    }

    let remote = format!("{dir}.upload.{}", ArchiveKind::TarGz.extension());
    if let Err(error) = link.upload(&remote, bytes).await {
        let _ = OsCli::new(executor)
            .file_api()
            .file(remote.as_str())
            .delete()
            .run()
            .await;
        return Err(format!("Uploading the archive failed: {error}"));
    }
    Ok(AppSource::Archive {
        dir: dir.to_string(),
        archive: remote,
    })
}

/// `docker compose up` and the wait for its containers, run on the host when its agent can.
pub(super) async fn compose_up(
    access: &Access<'_>,
    compose: &ComposePlan,
    pull: bool,
    log: &mut DeployLog,
) -> Result<(), String> {
    let task = ComposeUp {
        files: compose_files(compose),
        custom: compose.command.clone(),
        build: matches!(compose.source, ComposeSource::Git { .. }),
        pull,
        ready_cap_secs: laravel::config().section::<Timeouts>().deploy_secs,
    };
    rollout_task::hand_over(access.link, access.executor, task, access.swap, log).await
}

pub(crate) async fn registry_sign_in(
    registry: &RegistryLogin,
    link: &ServerExecutor,
    executor: &CommandExecutor,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    log.step(format!("Signing in to registry {}", registry.host)).await;
    docker_login(registry, link, executor, swap, log).await
}

pub(super) fn sign_in(registry: &RegistryLogin) -> RegistrySignIn {
    RegistrySignIn {
        host: registry.host.clone(),
        username: registry.username.clone(),
        password: Secret::new(registry.password.expose()),
    }
}

pub(crate) async fn docker_login(
    registry: &RegistryLogin,
    link: &ServerExecutor,
    executor: &CommandExecutor,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let task = SignInRegistry {
        registry: sign_in(registry),
    };
    rollout_task::step(link, executor, task, swap, log).await
}

/// Fetches an application's source and builds its image on this host; shared by standalone and
/// Swarm deploys, which differ only in how the image is then run.
pub(super) async fn fetch_and_build(
    plan: &DeployPlan,
    link: &ServerExecutor,
    executor: &CommandExecutor,
    auth: Option<&RepositoryAuth>,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let DeployPlan::App {
        dir,
        drop,
        build,
        builder,
        notes,
        patches,
        ..
    } = plan
    else {
        return Ok(());
    };
    let source = match drop {
        Some(source) => upload_drop(link, executor, dir, source, swap, log).await?,
        None => git_source(plan, executor, auth, swap).ok_or("The service has no source to build.")?,
    };
    let task = BuildApplication {
        source,
        recipe: BuildRecipe(build.clone()),
        builder: builder.to_string(),
        notes: notes.clone(),
    };
    let seen = rollout_task::step(link, executor, task, swap, log).await?;
    patches.keep_seen(seen);
    Ok(())
}

/// The checkout an application that was not uploaded is built from.
pub(super) fn git_source(
    plan: &DeployPlan,
    executor: &CommandExecutor,
    auth: Option<&RepositoryAuth>,
    swap: &Swap,
) -> Option<AppSource> {
    let DeployPlan::App {
        dir,
        repo_url,
        branch,
        submodules,
        patches,
        ..
    } = plan
    else {
        return None;
    };
    Some(AppSource::Git {
        checkout: Checkout {
            dir: dir.clone(),
            url: Secret::new(repository_url(repo_url, auth)),
            branch: branch.clone(),
            submodules: *submodules,
            auth: repository_key(executor, auth, swap),
            revision: None,
            keep_replaced: false,
            written_before: patch_paths(&patches.written_before),
            patches: patches.apply.iter().map(PlannedPatch::to_file).collect(),
        },
    })
}

fn patch_paths<'a>(paths: impl IntoIterator<Item = &'a PatchPath>) -> Vec<String> {
    paths.into_iter().map(|path| path.as_str().to_string()).collect()
}

/// The compose file, variables and config files of this deployment, as its host is given them.
pub(super) fn compose_release(compose: &ComposePlan, access: &Access<'_>) -> ComposeRelease {
    let auth = access.auth;
    let input = match &compose.source {
        ComposeSource::Raw { yaml } => ComposeInput::Raw {
            yaml: Secret::new(yaml),
        },
        ComposeSource::Git {
            repo_url,
            branch,
            checkout,
            submodules,
        } => ComposeInput::Git {
            checkout: Checkout {
                dir: checkout.clone(),
                url: Secret::new(repository_url(repo_url, auth)),
                branch: branch.clone(),
                submodules: *submodules,
                auth: repository_key(access.executor, auth, access.swap),
                revision: compose.revision.clone(),
                keep_replaced: true,
                written_before: patch_paths(&compose.patches.written_before),
                patches: compose.patches.apply.iter().map(PlannedPatch::to_file).collect(),
            },
        },
    };
    ComposeRelease {
        dir: compose.dir.clone(),
        env_path: compose.env_path.clone(),
        env: Secret::new(&compose.env_file),
        file: compose.file.clone(),
        input,
        configs: compose
            .files
            .iter()
            .map(|(name, content)| (name.clone(), Secret::new(content)))
            .collect(),
    }
}

/// Puts the files of [`compose_release`] on the host.
async fn prepare_compose(compose: &ComposePlan, access: &Access<'_>, log: &mut DeployLog) -> Result<(), String> {
    let task = PrepareCompose {
        release: compose_release(compose, access),
    };
    let seen = rollout_task::step(access.link, access.executor, task, access.swap, log).await?;
    compose.patches.keep_seen(seen);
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

pub(super) fn compose_files(compose: &ComposePlan) -> ComposeFiles {
    ComposeFiles {
        project: compose.project.clone(),
        file: compose.file.clone(),
        env_path: compose.env_path.clone(),
    }
}

/// `docker stack deploy` ignores `build:`, so those images are built (and pushed, when the service
/// has a registry) first. Returns the compose file that names them.
async fn build_stack_images(
    compose: &ComposePlan,
    yaml: &str,
    access: &Access<'_>,
    on_cluster: bool,
    log: &mut DeployLog,
) -> Result<Option<String>, String> {
    let repo = compose.push_repo.clone().unwrap_or_else(|| compose.image_repo());
    let Some(build) = stack_build(yaml, &repo, compose.release)? else {
        return Ok(None);
    };
    let path = format!("{}/openoxide-build.yml", compose.dir);
    let task = BuildStackImages {
        build: StackImages {
            files: compose_files(compose),
            override_file: path.clone(),
            override_yaml: Secret::new(build.yaml),
            images: build.images,
            pull: compose.pull,
            push: compose.push_repo.is_some(),
            single_node_only: on_cluster && compose.push_repo.is_none(),
        },
    };
    rollout_task::step(access.link, access.executor, task, access.swap, log).await?;
    Ok(Some(path))
}

/// Writes the file that places a stack's unconstrained services on the target node.
async fn write_stack_placement(
    compose: &ComposePlan,
    yaml: &str,
    access: &Access<'_>,
    node_id: &str,
    log: &mut DeployLog,
) -> Result<Option<String>, String> {
    let Some((content, names)) = stack::placement_override(yaml, node_id)? else {
        return Ok(None);
    };
    let path = format!("{}/openoxide-placement.yml", compose.dir);
    log.step(format!("Placing {} on the target node", names.join(", ")))
        .await;
    let task = WriteComposeOverride {
        path: path.clone(),
        content: Secret::new(content),
    };
    rollout_task::step(access.link, access.executor, task, access.swap, log).await?;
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
        registry: registry.map(sign_in),
        proxy_network: TRAEFIK_NETWORK.to_string(),
        ready_cap_secs: timeouts.deploy_secs,
        restore_secs: timeouts.restore_secs,
    };
    rollout_task::run(link, executor, task, swap, log).await
}

pub(super) fn spec(plan: &ContainerPlan) -> ContainerSpec {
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
            fetch_and_build(plan, uploader, executor, auth, swap, log).await?;
            rollout(container, ImageSource::Built, None, uploader, executor, swap, log).await?;
        }
        DeployPlan::Compose(compose) => {
            let cluster = cluster.filter(|_| compose.stack);
            if let Some(cluster) = cluster {
                stack::preflight(uploader, executor, cluster, swap, log).await?;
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
            if let Err(error) = prepare_compose(compose, &access, log).await {
                if let Previous::Healthy(previous) = &*previous {
                    previous.write_back(compose, &access, log).await?;
                }
                swap.set_compose(None);
                return Err(error);
            }

            if compose.stack {
                let yaml = stack_yaml(compose, &cli, uploader).await?;
                let built = build_stack_images(compose, &yaml, &access, cluster.is_some(), log).await?;
                let placement = match cluster.map(|cluster| &cluster.target) {
                    Some(PlacementTarget::Node { node_id, .. }) => {
                        write_stack_placement(compose, &yaml, &access, node_id, log).await?
                    }
                    _ => None,
                };
                let overrides: Vec<String> = built.into_iter().chain(placement).collect();
                stack::deploy(uploader, executor, compose, &overrides, swap, log).await?;
            } else {
                swap.set_compose(undo(true));
                let leftover = RemovePreviousStack {
                    stack: compose.project.clone(),
                };
                rollout_task::step(uploader, executor, leftover, swap, log).await?;
                if let Err(error) = compose_up(&access, compose, compose.pull, log).await {
                    let message = compose_restore::restore(&previous, compose, &access, error, log).await;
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
