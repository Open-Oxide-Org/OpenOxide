use crate::utils::{
    exec::{ArgBuilder, ExecError, ExecOutput, ExecResult},
    git::{GitBranch, client::GitCli, types::GitAuth},
};
use tokio_util::sync::CancellationToken;

// ── LsRemoteBuilder ──────────────────────────────────────────────────────────

pub struct LsRemoteBuilder<'a> {
    cli: &'a GitCli,
    repository: String,
    args: ArgBuilder,
}

impl<'a> LsRemoteBuilder<'a> {
    pub(crate) fn new(cli: &'a GitCli, repository: impl Into<String>) -> Self {
        Self {
            cli,
            repository: repository.into(),
            args: ArgBuilder::cmd(&["ls-remote"]),
        }
    }

    pub fn heads(mut self) -> Self {
        self.args.flag("--heads");
        self
    }
    pub fn tags(mut self) -> Self {
        self.args.flag("--tags");
        self
    }
    pub fn symref(mut self) -> Self {
        self.args.flag("--symref");
        self
    }
    pub fn ref_pattern(mut self, pattern: impl Into<String>) -> Self {
        self.args.push(pattern.into());
        self
    }
    pub fn auth(mut self, auth: GitAuth) -> Self {
        let (k, v) = auth.to_config();
        self.args.insert_pair(0, "-c", format!("{}={}", k, v));
        self
    }

    pub fn print(&self) -> String {
        let mut a = self.args.clone();
        a.push(&self.repository);
        a.preview()
    }

    pub async fn output(self) -> ExecResult<ExecOutput> {
        let mut a = self.args;
        a.push(&self.repository);
        let built = a.build();
        let refs: Vec<&str> = built.iter().map(String::as_str).collect();
        self.cli.run(refs).await
    }

    pub async fn output_cancelled(self, cancel: &CancellationToken) -> ExecResult<ExecOutput> {
        let mut a = self.args;
        a.push(&self.repository);
        let built = a.build();
        let refs: Vec<&str> = built.iter().map(String::as_str).collect();
        self.cli.run_cancelled(refs, cancel).await
    }
}

// ── Tree and blob reads ──────────────────────────────────────────────────────

/// A regular file in a commit. Symbolic links and submodules are never listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub mode: String,
    pub blob: String,
    pub size: u64,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeListing {
    pub entries: Vec<TreeEntry>,
    /// More files matched than the limit kept.
    pub truncated: bool,
}

/// The most files one listing keeps.
pub const TREE_ENTRY_LIMIT: usize = 5_000;

/// `git ls-tree -r -l -z HEAD`: every file of the checked out commit.
pub struct LsTreeBuilder<'a> {
    cli: &'a GitCli,
    path: Option<String>,
    limit: usize,
}

impl LsTreeBuilder<'_> {
    /// Only the entries at `path`, matched literally.
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    fn args(&self) -> Vec<String> {
        let mut args = ArgBuilder::cmd(&["ls-tree", "-r", "-l", "-z", "HEAD"]);
        if let Some(path) = &self.path {
            args.push("--");
            args.push(path.clone());
        }
        args.build()
    }

    pub fn print(&self) -> String {
        self.cli.compile_command(&self.args())
    }

    pub async fn run(self) -> ExecResult<TreeListing> {
        let out = self.cli.run(self.args()).await?;
        Ok(parse_ls_tree(&out.stdout, self.limit))
    }
}

/// Parses `ls-tree -l -z` records: `<mode> <type> <object> <size>\t<path>\0`. Paths arrive
/// unquoted, so spaces, tabs and newlines in them are kept.
pub fn parse_ls_tree(output: &str, limit: usize) -> TreeListing {
    let mut files = output.split('\0').filter_map(|record| {
        let (header, path) = record.split_once('\t')?;
        let mut fields = header.split_ascii_whitespace();
        let (mode, kind, blob, size) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
        // `120000` is a symbolic link; a submodule (`160000`) is a commit, not a blob.
        if kind != "blob" || mode == "120000" {
            return None;
        }
        Some(TreeEntry {
            mode: mode.to_string(),
            blob: blob.to_string(),
            size: size.parse().ok()?,
            path: path.to_string(),
        })
    });
    let entries = files.by_ref().take(limit).collect();
    TreeListing {
        entries,
        truncated: files.next().is_some(),
    }
}

/// A full SHA-1 or SHA-256 object id, so it can never be read as an option or a revision.
pub fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `git cat-file blob <blob>`: the stored bytes. No `--filters`, which would run the
/// repository's own content filters.
pub struct CatFileBuilder<'a> {
    cli: &'a GitCli,
    blob: String,
}

impl CatFileBuilder<'_> {
    fn args(&self) -> ExecResult<Vec<String>> {
        if !is_object_id(&self.blob) {
            return Err(ExecError::InvalidData("Not a Git object id.".into()));
        }
        Ok(ArgBuilder::cmd(&["cat-file", "blob", &self.blob]).build())
    }

    pub fn print(&self) -> ExecResult<String> {
        Ok(self.cli.compile_command(&self.args()?))
    }

    /// Bytes that are not UTF-8 come back replaced; compare the length with the entry's size.
    pub async fn run(self) -> ExecResult<String> {
        Ok(self.cli.run(self.args()?).await?.stdout)
    }
}

impl GitCli {
    pub fn ls_tree(&self) -> LsTreeBuilder<'_> {
        LsTreeBuilder {
            cli: self,
            path: None,
            limit: TREE_ENTRY_LIMIT,
        }
    }

    pub fn cat_file(&self, blob: impl Into<String>) -> CatFileBuilder<'_> {
        CatFileBuilder {
            cli: self,
            blob: blob.into(),
        }
    }
}

pub struct GitQueries<'a>(pub(crate) &'a GitCli);

impl<'a> GitQueries<'a> {
    pub fn ls_remote(&self, repository: impl Into<String>) -> LsRemoteBuilder<'_> {
        LsRemoteBuilder::new(self.0, repository)
    }

    pub async fn remote_branches(&self, repository_url: &str, auth: Option<GitAuth>) -> ExecResult<Vec<GitBranch>> {
        let mut builder = self.ls_remote(repository_url).heads();
        if let Some(a) = auth {
            builder = builder.auth(a);
        }
        let out = builder.output().await?;
        parse_remote_branches(&out.stdout)
    }

    pub async fn remote_default_branch(
        &self,
        repository_url: &str,
        auth: Option<GitAuth>,
    ) -> ExecResult<Option<String>> {
        let mut builder = self.ls_remote(repository_url).symref().ref_pattern("HEAD");
        if let Some(a) = auth {
            builder = builder.auth(a);
        }
        let out = builder.output().await?;
        Ok(parse_remote_default_branch(&out.stdout))
    }

    pub async fn remote_default_branch_cancelled(
        &self,
        repository_url: &str,
        auth: Option<GitAuth>,
        cancel: &CancellationToken,
    ) -> ExecResult<Option<String>> {
        let mut builder = self.ls_remote(repository_url).symref().ref_pattern("HEAD");
        if let Some(a) = auth {
            builder = builder.auth(a);
        }
        let out = builder.output_cancelled(cancel).await?;
        Ok(parse_remote_default_branch(&out.stdout))
    }
}

fn parse_remote_default_branch(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let line = line.strip_prefix("ref: ")?;
        let (reference, target) = line.split_once(char::is_whitespace)?;
        if target.trim() != "HEAD" {
            return None;
        }
        reference.trim().strip_prefix("refs/heads/").map(str::to_owned)
    })
}

fn parse_remote_branches(output: &str) -> ExecResult<Vec<GitBranch>> {
    let mut branches = output
        .lines()
        .filter_map(|line| {
            let (_, reference) = line.split_once(char::is_whitespace)?;
            let name = reference.trim().strip_prefix("refs/heads/")?;
            Some(GitBranch {
                current: false,
                name: name.to_owned(),
            })
        })
        .collect::<Vec<_>>();
    branches.sort_by(|a, b| a.name.cmp(&b.name));
    branches.dedup_by(|a, b| a.name == b.name);
    Ok(branches)
}

#[cfg(test)]
#[path = "queries_test.rs"]
mod tests;
