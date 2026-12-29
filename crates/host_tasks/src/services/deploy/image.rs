use crate::prelude::*;
use crate::runtime::stream::follow;
use crate::services::deploy::checkout::{SeenBlobs, delete_directory, run as checkout};
use crate::services::deploy::common::ensure_dir;
use crate::tasks::deploy::image::{AppSource, BuildRecipe};
use crate::{DeployError, is_transient, retry};
use os::archive::tar::TarCompression;
use os::docker::DockerCli;
use os::docker::core::types::digest_for;
use os::exec::CommandExecutor;
use tokio_util::sync::CancellationToken;

pub(crate) async fn build(
    executor: &CommandExecutor,
    source: &AppSource,
    recipe: &BuildRecipe,
    builder: &str,
    notes: &[String],
) -> Result<SeenBlobs, String> {
    let cli = OsCli::new(executor);
    let seen = match source {
        AppSource::Git { checkout: source } => checkout(&cli, source).await?,
        AppSource::Archive { dir, archive } => {
            unpack(&cli, dir, archive).await?;
            Vec::new()
        }
    };

    emit::step(format!("Building image {} with {builder}", recipe.0.image));
    for note in notes {
        emit::log(note.clone());
    }
    let plan = recipe.0.plan().map_err(|error| error.to_string())?;
    // Cancelling a deployment drops this future, which stops the command.
    plan.run_streamed(executor, &CancellationToken::new(), |line| emit::log(line))
        .await
        .map_err(|e| format!("{builder} build failed: {e}"))?;
    Ok(seen)
}

pub(crate) async fn unpack(cli: &OsCli<'_>, dir: &str, archive: &str) -> Result<(), String> {
    let unpacked = async {
        delete_directory(cli, dir).await?;
        ensure_dir(cli, dir).await?;
        cli.archive(archive)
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
    let _ = cli.file_api().file(archive).delete().run().await;
    unpacked
}

pub(crate) async fn pull(docker: &DockerCli, image: &str) -> Result<(), String> {
    emit::step(format!("Pulling image {image}"));
    let images = docker.images();
    let mut delays = retry::delays();
    loop {
        let pull = images.pull(image).cancel_with(CancellationToken::new());
        match follow(|sender| pull.stream(sender)).await {
            Ok(()) => return Ok(()),
            Err(error) => match delays.next().filter(|_| is_transient(&error)) {
                Some(delay) => {
                    emit::step("Pull was interrupted; trying again");
                    tokio::time::sleep(delay).await;
                }
                None => return Err(DeployError::Pull(error).into()),
            },
        }
    }
}

pub(crate) async fn push_logged(docker: &DockerCli, image: &str) -> Result<(), String> {
    let images = docker.images();
    let out = retry::transient(|| images.push(image).run())
        .await
        .map_err(DeployError::Push)?;
    let text = out.stdout.trim_end();
    if !text.is_empty() {
        emit::log(text);
    }
    Ok(())
}

/// Tags the local image for the registry, pushes it and returns the digest the registry assigned.
pub(crate) async fn push(docker: &DockerCli, local: &str, target: &str) -> Result<String, String> {
    emit::step(format!("Pushing {target} so every node can pull it"));
    docker
        .images()
        .tag(local, target)
        .run()
        .await
        .map_err(|e| format!("docker tag failed: {e}"))?;
    push_logged(docker, target).await?;
    let inspect = retry::transient(|| async { docker.images().inspect(target).await })
        .await
        .map_err(DeployError::ImageInspect)?;
    digest_for(&inspect.repo_digests, target)
        .ok_or_else(|| format!("The registry did not report a digest for {target}."))
}
