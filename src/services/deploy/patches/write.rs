//! Writing a patch set over a checkout on a host.

use std::collections::HashSet;
use std::sync::PoisonError;

use host_tasks::ensure_dir;
use os::OsCli;
use os::exec::{ExecError, ExecOutput, ExecResult};
use secrecy::ExposeSecret;

use super::{PatchPath, PatchSet, PlannedPatch};
use crate::jobs::deploy_log::DeployLog;
use crate::models::PatchOperation;

/// `test` and `rev-parse` answer "no" by failing; anything else is a real error.
fn answered(result: ExecResult<ExecOutput>) -> Result<bool, ExecError> {
    match result {
        Ok(out) => Ok(out.status.success()),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

/// The first part of `path` that is a symbolic link; `checked` saves repeating round trips.
async fn symlink_in<'p>(
    cli: &OsCli<'_>,
    checkout: &str,
    path: &'p PatchPath,
    checked: &mut HashSet<String>,
) -> Result<Option<&'p str>, String> {
    for prefix in path.prefixes() {
        if checked.contains(prefix) {
            continue;
        }
        let full = format!("{checkout}/{prefix}");
        let link = cli.file_api().file(full.as_str()).is_symlink().run().await;
        if answered(link).map_err(|error| format!("Could not inspect {prefix}: {error}"))? {
            return Ok(Some(prefix));
        }
        checked.insert(prefix.to_string());
    }
    Ok(None)
}

/// Refuses anything that would write outside this checkout, or into a submodule.
async fn verify(cli: &OsCli<'_>, checkout: &str, patches: &[PlannedPatch]) -> Result<(), String> {
    let mut checked = HashSet::new();
    let mut plain_folders = HashSet::new();
    for patch in patches {
        let path = patch.path.as_str();
        if let Some(link) = symlink_in(cli, checkout, &patch.path, &mut checked).await? {
            return Err(format!(
                "Patch {path} refused: {link} is a symbolic link in the repository."
            ));
        }
        for folder in patch.path.prefixes().take_while(|prefix| *prefix != path) {
            if !plain_folders.insert(folder.to_string()) {
                continue;
            }
            let marker = format!("{checkout}/{folder}/.git");
            let found = cli.file_api().file(marker.as_str()).exists().run().await;
            if answered(found).map_err(|error| format!("Could not inspect {folder}: {error}"))? {
                return Err(format!("Patch {path} refused: it is inside the submodule {folder}."));
            }
        }
    }
    Ok(())
}

/// Removes files earlier patches wrote, so a removed patch does not linger; Git restores any it tracks.
pub(in crate::services::deploy) async fn clear<'p>(
    cli: &OsCli<'_>,
    checkout: &str,
    paths: impl IntoIterator<Item = &'p PatchPath>,
    log: &mut DeployLog,
) -> Result<(), String> {
    let mut checked = HashSet::new();
    for path in paths {
        let name = path.as_str();
        if let Some(link) = symlink_in(cli, checkout, path, &mut checked).await? {
            log.step(format!(
                "Warning: {name} was not cleared, because {link} is now a symbolic link"
            ))
            .await;
            continue;
        }
        let full = format!("{checkout}/{name}");
        match cli.file_api().file(full.as_str()).delete().run().await {
            Ok(_) => {}
            // Upstream may have made it a folder, which the checkout then owns.
            Err(ExecError::CommandFailed { .. }) => {
                log.step(format!("Warning: {name} could not be cleared")).await;
            }
            Err(error) => return Err(format!("Clearing {name} failed: {error}")),
        }
    }
    Ok(())
}

/// The blob the checked out commit has at `path`; `None` when it has none.
async fn committed_blob(cli: &OsCli<'_>, checkout: &str, path: &PatchPath) -> Result<Option<String>, String> {
    let git = Clone::clone(&cli.git()).with_repository(checkout);
    match git.rev_parse(&format!("HEAD:{}", path.as_str())).await {
        Ok(blob) => Ok(Some(blob).filter(|blob| !blob.is_empty())),
        Err(ExecError::CommandFailed { .. }) => Ok(None),
        Err(error) => Err(format!("Could not inspect {}: {error}", path.as_str())),
    }
}

fn drift_warning(patch: &PlannedPatch, committed: Option<&str>) -> Option<String> {
    let path = patch.path.as_str();
    let changed = matches!((patch.base_blob.as_deref(), committed), (Some(base), Some(now)) if base != now);
    let warning = match (patch.operation, committed) {
        (PatchOperation::Create, Some(_)) => format!("{path} already exists in the repository; the patch replaces it"),
        (PatchOperation::Update, None) => format!("{path} is not in the repository; the patch creates it"),
        (PatchOperation::Delete, None) => format!("{path} is not in the repository; there is nothing to delete"),
        (PatchOperation::Update, _) if changed => {
            format!("{path} changed in the repository since this patch was first applied; the patch replaces it")
        }
        (PatchOperation::Delete, _) if changed => {
            format!("{path} changed in the repository since this patch was first applied; it is still deleted")
        }
        _ => return None,
    };
    Some(format!("Warning: {warning}"))
}

/// Writes `set.apply` over the checkout. Every path is verified before the first change.
pub(in crate::services::deploy) async fn apply(
    cli: &OsCli<'_>,
    checkout: &str,
    set: &PatchSet,
    log: &mut DeployLog,
) -> Result<(), String> {
    if set.apply.is_empty() {
        return Ok(());
    }
    let count = set.apply.len();
    let noun = if count == 1 { "patch" } else { "patches" };
    log.step(format!("Applying {count} {noun}")).await;
    verify(cli, checkout, &set.apply).await?;
    for patch in &set.apply {
        let committed = committed_blob(cli, checkout, &patch.path).await?;
        if let Some(warning) = drift_warning(patch, committed.as_deref()) {
            log.step(warning).await;
        }
        if let (Some(id), None, Some(blob)) = (patch.id, &patch.base_blob, committed)
            && patch.operation != PatchOperation::Create
        {
            set.seen.lock().unwrap_or_else(PoisonError::into_inner).push((id, blob));
        }
        write_one(cli, checkout, patch, log).await?;
    }
    Ok(())
}

/// Puts an earlier deployment's patches back; the caller has checked out the commit they belong to.
pub(in crate::services::deploy) async fn reapply(
    cli: &OsCli<'_>,
    checkout: &str,
    patches: &[PlannedPatch],
    log: &mut DeployLog,
) -> Result<(), String> {
    verify(cli, checkout, patches).await?;
    for patch in patches {
        write_one(cli, checkout, patch, log).await?;
    }
    Ok(())
}

async fn write_one(cli: &OsCli<'_>, checkout: &str, patch: &PlannedPatch, log: &mut DeployLog) -> Result<(), String> {
    let path = patch.path.as_str();
    let full = format!("{checkout}/{path}");
    let Some(content) = &patch.content else {
        cli.file_api()
            .file(full.as_str())
            .delete()
            .run()
            .await
            .map_err(|error| format!("Deleting {path} failed: {error}"))?;
        log.step(format!("Patched {path} (delete)")).await;
        return Ok(());
    };
    if let Some((folder, _)) = path.rsplit_once('/') {
        ensure_dir(cli, &format!("{checkout}/{folder}")).await?;
    }
    let content = content.expose_secret();
    // Neither atomic nor with a mode, so a patched script stays executable.
    cli.file_api()
        .file(full.as_str())
        .write_stdin()
        .execute(content)
        .await
        .map_err(|error| format!("Writing {path} failed: {error}"))?;
    let verb = match patch.operation {
        PatchOperation::Create => "create",
        _ => "update",
    };
    let size = match content.len() {
        bytes if bytes < 1024 => format!("{bytes} B"),
        bytes => format!("{:.1} KiB", bytes as f64 / 1024.0),
    };
    log.step(format!("Patched {path} ({verb}, {size})")).await;
    Ok(())
}
