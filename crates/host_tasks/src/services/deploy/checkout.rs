//! A service's Git checkout on this machine, and the patches written over it.

use crate::services::deploy::common::ensure_dir;
use crate::tasks::deploy::common::Secret;
use std::collections::HashSet;
use std::time::Duration;

use os::exec::{ExecOutput, ExecResult};
use os::file::FileMode;
use os::git::types::GitAuth;
use tokio_util::sync::CancellationToken;

use crate::prelude::*;
use crate::runtime::stream::follow_until_idle;
use crate::{DeployError, is_transient, retry};

/// A server that stops sending mid-clone fails the deployment after this long, not at its 30 minute deadline.
const FETCH_IDLE_LIMIT: Duration = Duration::from_secs(180);

/// What Git authenticates with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepositoryKey {
    Token {
        token: Secret,
    },
    /// Written to `path` before use; whoever chose the path removes it.
    SshKey {
        path: String,
        key: Secret,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchKind {
    Create,
    Update,
    Delete,
}

/// One patch: a whole file written over the checkout, or removed from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchFile {
    pub id: Option<u64>,
    pub path: String,
    pub operation: PatchKind,
    pub content: Option<Secret>,
    pub base_blob: Option<String>,
}

/// Repository blobs found under patches that had none recorded, by patch id.
pub type SeenBlobs = Vec<(u64, String)>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checkout {
    pub dir: String,
    /// May carry credentials.
    pub url: Secret,
    pub branch: String,
    pub submodules: bool,
    pub auth: Option<RepositoryKey>,
    /// A commit to run instead of the branch's tip.
    pub revision: Option<String>,
    /// Moves a directory that is not yet a checkout aside instead of deleting it, as a compose
    /// stack may keep data under it.
    pub keep_replaced: bool,
    /// Files an earlier deployment wrote.
    pub written_before: Vec<String>,
    pub patches: Vec<PatchFile>,
}

/// The commit checked out in `dir`, or `None` when it is not a readable checkout.
pub async fn head_commit(cli: &OsCli<'_>, dir: &str) -> Option<String> {
    let head = Clone::clone(&cli.git()).with_repository(dir).rev_parse("HEAD").await;
    head.ok().filter(|sha| !sha.is_empty())
}

/// Brings the directory to the branch's tip, or `revision`, with the patches applied.
pub(crate) async fn run(cli: &OsCli<'_>, spec: &Checkout) -> Result<SeenBlobs, String> {
    emit::step(format!("Fetching branch {} into {}", spec.branch, spec.dir));
    let auth = authenticate(cli, spec.auth.as_ref()).await?;
    sync(cli, spec, auth.as_ref()).await?;
    if let Some(revision) = &spec.revision {
        emit::step(format!("Checking out commit {revision}"));
        checkout_commit(cli, &spec.dir, &spec.branch, revision, spec.submodules, auth.as_ref()).await?;
    }
    apply(cli, &spec.dir, &spec.patches).await
}

pub(crate) async fn authenticate(cli: &OsCli<'_>, auth: Option<&RepositoryKey>) -> Result<Option<GitAuth>, String> {
    Ok(match auth {
        None => None,
        Some(RepositoryKey::Token { token }) => Some(GitAuth::Token(token.expose().to_string())),
        Some(RepositoryKey::SshKey { path, key }) => {
            if let Some((dir, _)) = path.rsplit_once('/') {
                ensure_dir(cli, dir).await?;
            }
            cli.file_api()
                .file(path.as_str())
                .write_stdin()
                .mode(FileMode::OwnerReadWrite)
                .execute(format!("{}\n", key.expose().trim_end()))
                .await
                .map_err(|e| format!("writing the deploy key failed: {e}"))?;
            Some(GitAuth::SshKey(path.clone()))
        }
    })
}

async fn sync(cli: &OsCli<'_>, spec: &Checkout, auth: Option<&GitAuth>) -> Result<(), String> {
    let git = cli.git();
    let cancel = CancellationToken::new();
    let (dir, url, branch) = (spec.dir.as_str(), spec.url.expose(), spec.branch.as_str());

    if !directory_exists(cli, &format!("{dir}/.git")).await? {
        // Cloned beside the directory, which may hold an uploaded archive or half a clone.
        let staging = format!("{dir}.clone");
        delete_directory(cli, &staging).await?;
        let mut clone = git.clone(url).branch(branch).destination(&staging).progress();
        if let Some(auth) = auth {
            clone = clone.auth(auth.clone());
        }
        let cloned = Box::pin(follow_until_idle(FETCH_IDLE_LIMIT, |sender| {
            clone.stream_cancelled(sender, &cancel)
        }))
        .await;
        if let Err(error) = cloned {
            // The clone's own error is the one worth reporting.
            let _ = delete_directory(cli, &staging).await;
            return Err(format!("git clone failed: {error}"));
        }
        move_into_place(cli, &staging, dir, spec.keep_replaced).await?;
        return update_submodules(&git, dir, spec.submodules, auth).await;
    }

    // Fetching by URL follows a changed remote, and a forced checkout follows a force-push.
    let repository = Clone::clone(&git).with_repository(dir);
    let mut delays = retry::delays();
    loop {
        let mut fetch = repository
            .fetch()
            .end_of_options()
            .remote(url)
            .refspec(branch)
            .progress();
        if let Some(auth) = auth {
            fetch = fetch.auth(auth.clone());
        }
        let fetched = Box::pin(follow_until_idle(FETCH_IDLE_LIMIT, |sender| {
            fetch.stream_cancelled(sender, &cancel)
        }))
        .await;
        match fetched {
            Ok(()) => break,
            Err(error) => match delays.next().filter(|_| is_transient(&error)) {
                Some(delay) => {
                    emit::step("Fetch was interrupted; trying again");
                    tokio::time::sleep(delay).await;
                }
                None => return Err(DeployError::Fetch(error).into()),
            },
        }
    }
    // Only now that the fetch worked, so a failed one leaves the patched files alone.
    clear(cli, dir, &spec.written_before).await?;
    let out = repository
        .checkout()
        .force()
        .create_or_reset(branch)
        .start_point("FETCH_HEAD")
        .run()
        .await
        .map_err(|e| format!("git checkout failed: {e}"))?;

    output(&out);
    update_submodules(&git, dir, spec.submodules, auth).await
}

fn output(out: &ExecOutput) {
    for text in [&out.stdout, &out.stderr] {
        let text = text.trim_end();
        if !text.is_empty() {
            emit::log(text);
        }
    }
}

async fn directory_exists(cli: &OsCli<'_>, dir: &str) -> Result<bool, String> {
    match cli.dir_api().dir(dir).exists().run().await {
        Ok(_) => Ok(true),
        Err(ExecError::CommandFailed { code: Some(1), .. }) => Ok(false),
        Err(error) => Err(format!("Could not inspect {dir}: {error}")),
    }
}

pub(crate) async fn delete_directory(cli: &OsCli<'_>, dir: &str) -> Result<(), String> {
    cli.dir_api()
        .dir(dir)
        .delete()
        .run()
        .await
        .map(drop)
        .map_err(|e| format!("Clearing {dir} failed: {e}"))
}

async fn move_into_place(cli: &OsCli<'_>, staging: &str, dir: &str, keep_replaced: bool) -> Result<(), String> {
    let moved = |from: String, to: String| async move {
        cli.file_api()
            .file(from.as_str())
            .move_to(to.as_str())
            .force()
            .execute()
            .await
            .map(drop)
            .map_err(|e| format!("Moving {from} to {to} failed: {e}"))
    };
    if directory_exists(cli, dir).await? {
        if keep_replaced {
            // Succeeds, leaving nothing to move aside, only when the directory is empty.
            let _ = cli.dir_api().dir(dir).remove_if_empty().run().await;
            if directory_exists(cli, dir).await? {
                let aside = format!("{dir}.replaced-{}", uuid::Uuid::new_v4().simple());
                emit::step(format!("{dir} was not a Git checkout; it was moved to {aside}"));
                moved(dir.to_string(), aside).await?;
            }
        } else {
            delete_directory(cli, dir).await?;
        }
    }
    moved(staging.to_string(), dir.to_string()).await
}

/// Checks `commit` out as `branch`, with the submodules that commit records.
pub(crate) async fn checkout_commit(
    cli: &OsCli<'_>,
    dir: &str,
    branch: &str,
    commit: &str,
    submodules: bool,
    auth: Option<&GitAuth>,
) -> Result<(), String> {
    let git = cli.git();
    Clone::clone(&git)
        .with_repository(dir)
        .checkout()
        .force()
        .create_or_reset(branch)
        .start_point(commit)
        .run()
        .await
        .map_err(|e| format!("git checkout failed: {e}"))?;
    update_submodules(&git, dir, submodules, auth).await
}

/// A checkout leaves submodule directories empty (or at an old commit) until they are updated.
async fn update_submodules(
    git: &os::git::GitCli,
    dir: &str,
    enabled: bool,
    auth: Option<&GitAuth>,
) -> Result<(), String> {
    if !enabled {
        return Ok(());
    }
    let repository = Clone::clone(git).with_repository(dir);
    let mut update = repository.submodule().update().init().recursive();
    if let Some(auth) = auth {
        update = update.auth(auth.clone());
    }
    let out = update
        .run()
        .await
        .map_err(|e| format!("git submodule update failed: {e}"))?;
    output(&out);
    Ok(())
}

/// `test` and `rev-parse` answer "no" by failing; anything else is a real error.
fn answered(result: ExecResult<ExecOutput>) -> Result<bool, ExecError> {
    match result {
        Ok(out) => Ok(out.status.success()),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Every folder above the file, then the file itself.
fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end]).chain([path])
}

/// The first part of `path` that is a symbolic link; `checked` saves repeating round trips.
async fn symlink_in<'p>(
    cli: &OsCli<'_>,
    checkout: &str,
    path: &'p str,
    checked: &mut HashSet<String>,
) -> Result<Option<&'p str>, String> {
    for prefix in prefixes(path) {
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
async fn verify(cli: &OsCli<'_>, checkout: &str, patches: &[PatchFile]) -> Result<(), String> {
    let mut checked = HashSet::new();
    let mut plain_folders = HashSet::new();
    for patch in patches {
        let path = patch.path.as_str();
        if let Some(link) = symlink_in(cli, checkout, path, &mut checked).await? {
            return Err(format!(
                "Patch {path} refused: {link} is a symbolic link in the repository."
            ));
        }
        for folder in prefixes(path).take_while(|prefix| *prefix != path) {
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
pub(crate) async fn clear(cli: &OsCli<'_>, checkout: &str, paths: &[String]) -> Result<(), String> {
    let mut checked = HashSet::new();
    for name in paths {
        if let Some(link) = symlink_in(cli, checkout, name, &mut checked).await? {
            emit::step(format!(
                "Warning: {name} was not cleared, because {link} is now a symbolic link"
            ));
            continue;
        }
        let full = format!("{checkout}/{name}");
        match cli.file_api().file(full.as_str()).delete().run().await {
            Ok(_) => {}
            // Upstream may have made it a folder, which the checkout then owns.
            Err(ExecError::CommandFailed { .. }) => emit::step(format!("Warning: {name} could not be cleared")),
            Err(error) => return Err(format!("Clearing {name} failed: {error}")),
        }
    }
    Ok(())
}

/// The blob the checked out commit has at `path`; `None` when it has none.
async fn committed_blob(cli: &OsCli<'_>, checkout: &str, path: &str) -> Result<Option<String>, String> {
    let git = Clone::clone(&cli.git()).with_repository(checkout);
    match git.rev_parse(&format!("HEAD:{path}")).await {
        Ok(blob) => Ok(Some(blob).filter(|blob| !blob.is_empty())),
        Err(ExecError::CommandFailed { .. }) => Ok(None),
        Err(error) => Err(format!("Could not inspect {path}: {error}")),
    }
}

fn drift_warning(patch: &PatchFile, committed: Option<&str>) -> Option<String> {
    let path = patch.path.as_str();
    let changed = matches!((patch.base_blob.as_deref(), committed), (Some(base), Some(now)) if base != now);
    let warning = match (patch.operation, committed) {
        (PatchKind::Create, Some(_)) => format!("{path} already exists in the repository; the patch replaces it"),
        (PatchKind::Update, None) => format!("{path} is not in the repository; the patch creates it"),
        (PatchKind::Delete, None) => format!("{path} is not in the repository; there is nothing to delete"),
        (PatchKind::Update, _) if changed => {
            format!("{path} changed in the repository since this patch was first applied; the patch replaces it")
        }
        (PatchKind::Delete, _) if changed => {
            format!("{path} changed in the repository since this patch was first applied; it is still deleted")
        }
        _ => return None,
    };
    Some(format!("Warning: {warning}"))
}

/// Writes the patches over the checkout. Every path is verified before the first change.
async fn apply(cli: &OsCli<'_>, checkout: &str, patches: &[PatchFile]) -> Result<SeenBlobs, String> {
    let mut seen = Vec::new();
    if patches.is_empty() {
        return Ok(seen);
    }
    let count = patches.len();
    let noun = if count == 1 { "patch" } else { "patches" };
    emit::step(format!("Applying {count} {noun}"));
    verify(cli, checkout, patches).await?;
    for patch in patches {
        let committed = committed_blob(cli, checkout, &patch.path).await?;
        if let Some(warning) = drift_warning(patch, committed.as_deref()) {
            emit::step(warning);
        }
        if let (Some(id), None, Some(blob)) = (patch.id, &patch.base_blob, committed)
            && patch.operation != PatchKind::Create
        {
            seen.push((id, blob));
        }
        write_one(cli, checkout, patch).await?;
    }
    Ok(seen)
}

/// Puts an earlier deployment's patches back; the caller has checked out the commit they belong to.
pub(crate) async fn reapply(cli: &OsCli<'_>, checkout: &str, patches: &[PatchFile]) -> Result<(), String> {
    verify(cli, checkout, patches).await?;
    for patch in patches {
        write_one(cli, checkout, patch).await?;
    }
    Ok(())
}

async fn write_one(cli: &OsCli<'_>, checkout: &str, patch: &PatchFile) -> Result<(), String> {
    let path = patch.path.as_str();
    let full = format!("{checkout}/{path}");
    let Some(content) = &patch.content else {
        cli.file_api()
            .file(full.as_str())
            .delete()
            .run()
            .await
            .map_err(|error| format!("Deleting {path} failed: {error}"))?;
        emit::step(format!("Patched {path} (delete)"));
        return Ok(());
    };
    if let Some((folder, _)) = path.rsplit_once('/') {
        ensure_dir(cli, &format!("{checkout}/{folder}")).await?;
    }
    let content = content.expose();
    // Neither atomic nor with a mode, so a patched script stays executable.
    cli.file_api()
        .file(full.as_str())
        .write_stdin()
        .execute(content)
        .await
        .map_err(|error| format!("Writing {path} failed: {error}"))?;
    let verb = match patch.operation {
        PatchKind::Create => "create",
        _ => "update",
    };
    let size = match content.len() {
        bytes if bytes < 1024 => format!("{bytes} B"),
        bytes => format!("{:.1} KiB", bytes as f64 / 1024.0),
    };
    emit::step(format!("Patched {path} ({verb}, {size})"));
    Ok(())
}
