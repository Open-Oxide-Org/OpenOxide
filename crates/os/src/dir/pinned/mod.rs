//! File operations inside one directory that cannot be redirected by a symlink.
//!
//! `OsCli::dir(path).pinned()` takes the canonical path of a directory and the names inside it.
//! [`PinnedDir::in_container`] runs the same operations inside a running container, with scripts
//! that BusyBox can run too.

mod container_scripts;
mod entry;
mod failure;
mod scripts;

pub use entry::{DirEntry, DirListing, EntryKind, parse_listing};
pub use failure::{PinnedError, PinnedFailure};

use scripts::{HOST, Scripts};

use crate::docker::DockerCli;
use crate::exec::{CommandExecutor, ExecError, ExecOutput};

pub struct PinnedDir<'a> {
    executor: &'a CommandExecutor,
    path: String,
    container: Option<String>,
    scripts: &'static Scripts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub kind: EntryKind,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileContent {
    /// The whole file's size, which `bytes` falls short of when it was capped.
    pub size: u64,
    pub mode: u32,
    pub modified: i64,
    pub bytes: Vec<u8>,
}

impl<'a> PinnedDir<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, path: String) -> Self {
        Self {
            executor,
            path,
            container: None,
            scripts: &HOST,
        }
    }

    /// The same directory inside the running container `id`, reached through `docker exec` as
    /// its root user.
    pub fn in_container(mut self, id: impl Into<String>) -> Self {
        self.container = Some(id.into());
        self.scripts = &container_scripts::CONTAINER;
        self
    }

    /// Fails unless this container has a shell and the tools the other operations call.
    pub async fn probe(&self) -> Result<(), PinnedError> {
        self.run(container_scripts::PROBE, &[]).await.map(drop)
    }

    pub async fn list(&self, limit: usize) -> Result<DirListing, PinnedError> {
        // One record past the limit shows that there was more.
        let fields = ((limit + 1) * entry::FIELDS).to_string();
        let output = self.bytes(self.scripts.list, &[&fields]).await?;
        parse_listing(&output, limit).ok_or(PinnedError::Garbled)
    }

    /// Where `name` leads once every symlink is followed.
    pub async fn resolve(&self, name: &str) -> Result<Resolved, PinnedError> {
        let output = self.run(self.scripts.resolve, &[name]).await?;
        let (kind, path) = output.stdout.split_once('\0').ok_or(PinnedError::Garbled)?;
        let kind = match kind {
            "d" => EntryKind::Directory,
            "f" => EntryKind::File,
            _ => EntryKind::Other,
        };
        Ok(Resolved {
            kind,
            path: path.to_owned(),
        })
    }

    /// The first `max` bytes of a regular file.
    pub async fn read(&self, name: &str, max: u64) -> Result<FileContent, PinnedError> {
        self.read_as(name, max, "prefix").await
    }

    /// The whole of a regular file, refused when it is larger than `max`.
    pub async fn read_whole(&self, name: &str, max: u64) -> Result<FileContent, PinnedError> {
        self.read_as(name, max, "whole").await
    }

    async fn read_as(&self, name: &str, max: u64, extent: &str) -> Result<FileContent, PinnedError> {
        let output = self.bytes(self.scripts.read, &[name, &max.to_string(), extent]).await?;
        let header_end = output
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or(PinnedError::Garbled)?;
        let header = std::str::from_utf8(&output[..header_end]).map_err(|_| PinnedError::Garbled)?;
        let mut header = header.split(' ');
        let mut next = || header.next().ok_or(PinnedError::Garbled);
        let size = next()?.parse().map_err(|_| PinnedError::Garbled)?;
        let mode = u32::from_str_radix(next()?, 8).map_err(|_| PinnedError::Garbled)?;
        let modified = next()?.parse().map_err(|_| PinnedError::Garbled)?;
        Ok(FileContent {
            size,
            mode,
            modified,
            bytes: output[header_end + 1..].to_vec(),
        })
    }

    /// Swaps in `content` with the old file's owner and mode, provided it still hashes to
    /// `expected_sha256`.
    pub async fn replace(&self, name: &str, expected_sha256: &str, content: &[u8]) -> Result<(), PinnedError> {
        let length = content.len().to_string();
        self.send(self.scripts.replace, &[name, expected_sha256, &length], content)
            .await
    }

    pub async fn create_file(&self, name: &str) -> Result<(), PinnedError> {
        self.run(self.scripts.create_file, &[name]).await.map(drop)
    }

    pub async fn create_dir(&self, name: &str) -> Result<(), PinnedError> {
        self.run(self.scripts.create_dir, &[name]).await.map(drop)
    }

    /// Renames within this directory, never over something else.
    pub async fn rename(&self, name: &str, to: &str) -> Result<(), PinnedError> {
        self.run(self.scripts.rename, &[name, to]).await.map(drop)
    }

    /// Removes a file, a link itself, or a directory with everything in it.
    pub async fn remove(&self, name: &str) -> Result<(), PinnedError> {
        self.run(self.scripts.remove, &[name]).await.map(drop)
    }

    /// Starts an upload towards `name`; returns the staging file that [`append`](Self::append)
    /// fills and [`commit`](Self::commit) moves into place.
    pub async fn stage(&self, name: &str) -> Result<String, PinnedError> {
        let output = self.run(self.scripts.stage, &[name]).await?;
        let staged = output.stdout.trim_end().to_owned();
        if staged.is_empty() || staged.contains('/') {
            return Err(PinnedError::Garbled);
        }
        Ok(staged)
    }

    pub async fn append(&self, staged: &str, chunk: &[u8]) -> Result<(), PinnedError> {
        self.send(self.scripts.append, &[staged], chunk).await
    }

    pub async fn commit(&self, staged: &str, name: &str, size: u64, sha256: &str) -> Result<(), PinnedError> {
        self.run(self.scripts.commit, &[staged, name, &size.to_string(), sha256])
            .await
            .map(drop)
    }

    pub async fn discard(&self, staged: &str) -> Result<(), PinnedError> {
        self.run(self.scripts.discard, &[staged]).await.map(drop)
    }

    /// The program and arguments that run `script`, on the host or through `docker exec`.
    fn command(&self, script: &str, values: &[&str], stdin: bool) -> (&'static str, Vec<String>) {
        let shell = ["-c", script, "sh", self.path.as_str()];
        let args = shell.iter().chain(values).map(ToString::to_string);
        let Some(id) = &self.container else {
            return ("sh", args.collect());
        };
        let docker = DockerCli::from_executor(self.executor.clone());
        let containers = docker.containers();
        let mut exec = containers.exec(id.as_str()).user("0").workdir("/");
        if stdin {
            exec = exec.interactive();
        }
        ("docker", exec.build_args(std::iter::once("sh".to_owned()).chain(args)))
    }

    fn failure(&self, error: ExecError) -> PinnedError {
        match error {
            ExecError::CommandFailed { ref stderr, .. }
                if self.container.is_some() && stderr.contains("Read-only file system") =>
            {
                PinnedFailure::ReadOnly.into()
            }
            other => other.into(),
        }
    }

    async fn run(&self, script: &str, values: &[&str]) -> Result<ExecOutput, PinnedError> {
        let (program, args) = self.command(script, values, false);
        self.executor
            .run(program, args)
            .await
            .map_err(|error| self.failure(error))
    }

    async fn bytes(&self, script: &str, values: &[&str]) -> Result<Vec<u8>, PinnedError> {
        let (program, args) = self.command(script, values, false);
        let output = self.executor.run_bytes(program, args).await;
        Ok(output.map_err(|error| self.failure(error))?.stdout)
    }

    async fn send(&self, script: &str, values: &[&str], stdin: &[u8]) -> Result<(), PinnedError> {
        let (program, args) = self.command(script, values, true);
        let output = self
            .executor
            .run_with_stdin(program, args, stdin)
            .await
            .map_err(|error| self.failure(error))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(self.failure(ExecError::CommandFailed {
                code: output.status.code(),
                stderr: output.stderr,
            }))
        }
    }
}
