//! A compose project's files: written for a release, and put back when one has to be undone.

use crate::prelude::*;
use crate::services::deploy::checkout::{
    Checkout, PatchFile, RepositoryKey, SeenBlobs, authenticate, checkout_commit, clear as clear_patches,
    reapply as reapply_patches, run as checkout_source,
};
use crate::services::deploy::common::{ensure_dir, write_env_file, write_file};
use crate::tasks::deploy::common::Secret;
use os::file::FileMode;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum ComposeInput {
    Raw { yaml: Secret },
    Git { checkout: Checkout },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComposeRelease {
    pub dir: String,
    pub env_path: String,
    pub env: Secret,
    pub file: String,
    pub input: ComposeInput,
    /// Config files under `<dir>/files`, as name and content.
    pub configs: Vec<(String, Secret)>,
}

/// Puts the compose file, variables and config files of a release on the machine.
pub(crate) async fn prepare(cli: &OsCli<'_>, release: &ComposeRelease) -> Result<SeenBlobs, String> {
    ensure_dir(cli, &release.dir).await?;
    write_env_file(cli, &release.env_path, release.env.expose()).await?;
    let seen = match &release.input {
        ComposeInput::Raw { yaml } => {
            emit::step(format!("Writing docker-compose.yml and .env to {}", release.dir));
            write_file(cli, &release.file, yaml.expose()).await?;
            Vec::new()
        }
        ComposeInput::Git { checkout } => {
            let seen = checkout_source(cli, checkout).await?;
            warn_overwritten_env(release, checkout);
            write_adjacent_env(cli, release).await?;
            seen
        }
    };

    if !release.configs.is_empty() {
        let files = format!("{}/files", release.dir);
        emit::step(format!("Writing config files to {files}"));
        ensure_dir(cli, &files).await?;
        for (name, content) in &release.configs {
            write_file(cli, &format!("{files}/{name}"), content.expose()).await?;
        }
    }
    Ok(seen)
}

/// A repository's compose file may read `.env` from its own directory, so the service's variables go
/// there too. A committed `.env` survives when the service has none.
async fn write_adjacent_env(cli: &OsCli<'_>, release: &ComposeRelease) -> Result<(), String> {
    let Some((dir, _)) = release.file.rsplit_once('/') else {
        return Ok(());
    };
    let path = format!("{dir}/.env");
    if release.env.expose().trim().is_empty() {
        match cli.file_api().file(path.as_str()).exists().run().await {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(_) | Err(ExecError::CommandFailed { .. }) => {}
            Err(error) => return Err(format!("Could not inspect {path}: {error}")),
        }
    }
    // A repository may commit `.env` as a symlink, which a plain write would follow as root.
    let file = || cli.file_api().file(path.as_str());
    match file().is_symlink().run().await {
        Ok(out) if out.status.success() => {
            let removed = file().delete().run().await;
            removed.map_err(|error| format!("Could not remove the symlink {path}: {error}"))?;
        }
        Ok(_) | Err(ExecError::CommandFailed { .. }) => {}
        Err(error) => return Err(format!("Could not inspect {path}: {error}")),
    }
    file()
        .write_stdin()
        .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
        .atomic()
        .execute(release.env.expose())
        .await
        .map_err(|error| format!("write {path} failed: {error}"))
}

fn warn_overwritten_env(release: &ComposeRelease, checkout: &Checkout) {
    if release.env.expose().trim().is_empty() {
        return;
    }
    let Some((dir, _)) = release.file.rsplit_once('/') else {
        return;
    };
    let env = format!("{dir}/.env");
    if checkout
        .patches
        .iter()
        .any(|patch| format!("{}/{}", checkout.dir, patch.path) == env)
    {
        emit::step("Warning: the .env patch beside the compose file is replaced by the service's variables");
    }
}

/// Where the compose file of the version being brought back comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum RestoreInput {
    Yaml {
        yaml: Secret,
    },
    Commit {
        checkout: String,
        branch: String,
        commit: String,
        submodules: bool,
        auth: Option<RepositoryKey>,
        /// Patched files to remove before the commit is checked out.
        clear: Vec<String>,
        reapply: Vec<PatchFile>,
    },
    Untouched,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComposeRevert {
    pub dir: String,
    pub env_path: String,
    pub env: Secret,
    pub file: String,
    pub input: RestoreInput,
    /// Other files to write back, by full path.
    pub files: Vec<(String, Secret)>,
}

pub(crate) async fn write_back(cli: &OsCli<'_>, revert: &ComposeRevert) -> Result<(), String> {
    ensure_dir(cli, &revert.dir).await?;
    write_env_file(cli, &revert.env_path, revert.env.expose()).await?;
    match &revert.input {
        RestoreInput::Yaml { yaml } => write_file(cli, &revert.file, yaml.expose()).await?,
        RestoreInput::Commit {
            checkout: dir,
            branch,
            commit,
            submodules,
            auth,
            clear,
            reapply,
        } => {
            let auth = authenticate(cli, auth.as_ref()).await?;
            clear_patches(cli, dir, clear).await?;
            checkout_commit(cli, dir, branch, commit, *submodules, auth.as_ref()).await?;
            reapply_patches(cli, dir, reapply).await?;
        }
        RestoreInput::Untouched => {}
    }
    for (path, content) in &revert.files {
        write_file(cli, path, content.expose()).await?;
    }
    Ok(())
}
