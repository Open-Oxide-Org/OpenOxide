//! A standalone application's whole deployment, run on its machine from source or image to route.

use std::time::Duration;

use os::exec::CommandExecutor;

use crate::prelude::*;
use crate::services::deploy::checkout::head_commit;
use crate::services::deploy::container::{connect_network, rollout_container};
use crate::services::deploy::image::build;
use crate::services::deploy::proxy::{attention, write_route};
use crate::services::deploy::registry::docker_login;
use crate::tasks::deploy::application::{
    ApplicationBuild, ApplicationRollout, DeployApplicationReport, NetworkOutcome, ReleaseProbe, RouteOutcome,
    RoutePublication,
};
use crate::tasks::deploy::image::AppSource;
use crate::tasks::deploy::registry::RegistrySignIn;

const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);

/// Everything up to the container swap fails the deployment. What follows it is reported instead,
/// as the new release is serving by then.
pub(crate) async fn deploy_application(
    build_first: Option<ApplicationBuild>,
    registry: Option<RegistrySignIn>,
    rollout: ApplicationRollout,
    release: ReleaseProbe,
    routes: Option<RoutePublication>,
) -> Result<DeployApplicationReport, String> {
    let executor = ctx::executor();
    let cli = OsCli::new(&executor);
    let phases = 2 + u32::from(build_first.is_some()) + u32::from(routes.is_some());
    let mut done = 0;
    let mut advance = || {
        done += 1;
        emit::progress(done, phases);
    };

    // Signed in first, as a build may pull its base image from the registry too.
    if let Some(registry) = &registry {
        emit::step(format!("Signing in to registry {}", registry.host));
        docker_login(
            &cli.docker(),
            &registry.host,
            &registry.username,
            registry.password.expose(),
        )
        .await?;
    }
    let mut seen = Vec::new();
    if let Some(job) = build_first {
        let built = build(&executor, &job.source, &job.recipe, &job.builder, &job.notes).await;
        remove_key(&cli, &job.source).await;
        seen = built?;
        advance();
    }

    let ApplicationRollout {
        container,
        source,
        proxy_network,
        ready_cap_secs,
        restore_secs,
    } = rollout;
    let (name, image) = (container.name.clone(), container.image.clone());
    rollout_container(container, source, None, proxy_network, ready_cap_secs, restore_secs).await?;
    advance();

    let mut report = DeployApplicationReport {
        seen,
        image,
        image_id: None,
        commit_sha: None,
        manifests: Vec::new(),
        networks: Vec::new(),
        route: RouteOutcome::Unchanged,
        proxy_attention: None,
    };
    if let Some(routes) = routes {
        if let Some(check) = &routes.proxy {
            report.proxy_attention = attention(&cli, check).await;
        }
        let docker = cli.docker();
        for network in routes.networks {
            let error = connect_network(&docker, &network, &name).await.err();
            report.networks.push(NetworkOutcome { network, error });
        }
        emit::step("Updating domain routing");
        report.route = match write_route(&cli, &routes.dir, &routes.file, routes.config.as_ref()).await {
            Ok(()) => RouteOutcome::Written,
            Err(error) => RouteOutcome::Failed { error },
        };
        advance();
    }

    record(&executor, &name, release, &mut report).await;
    advance();
    Ok(report)
}

/// The checkout's deploy key, which nothing else on this machine needs once it is fetched.
async fn remove_key(cli: &OsCli<'_>, source: &AppSource) {
    let AppSource::Git { checkout } = source else {
        return;
    };
    let Some(crate::RepositoryKey::SshKey { path, .. }) = &checkout.auth else {
        return;
    };
    if let Err(error) = cli.file_api().file(path.as_str()).delete().run().await {
        emit::step(format!(
            "Warning: the deploy key {path} was left on the server: {error}"
        ));
    }
}

/// What the panel records about the release. Anything unreadable only disables rollback.
async fn record(
    executor: &CommandExecutor,
    container: &str,
    release: ReleaseProbe,
    report: &mut DeployApplicationReport,
) {
    let cli = OsCli::new(executor);
    if release.image_id {
        let image = cli
            .docker()
            .containers()
            .inspect_cmd(container)
            .format("{{.Image}}")
            .run()
            .await;
        report.image_id = image
            .ok()
            .map(|out| out.stdout.trim().to_string())
            .filter(|id| !id.is_empty());
    }
    if let Some(dir) = &release.commit_dir {
        report.commit_sha = head_commit(&cli, dir).await;
    }
    let Some(manifests) = release.manifests else {
        return;
    };
    let read = async {
        for name in &manifests.names {
            let path = format!("{}/{name}", manifests.dir);
            let file = cli.file_api().file(path.as_str()).read();
            let out = file.max_bytes(manifests.max_bytes + 1).execute().await;
            // A cut copy must never be used.
            if let Ok(out) = out
                && out.status.success()
                && out.stdout.len() as u64 <= manifests.max_bytes
            {
                report.manifests.push((name.clone(), out.stdout));
            }
        }
    };
    let _ = tokio::time::timeout(MANIFEST_TIMEOUT, read).await;
}
