use super::command::RcloneCommand;
use super::target::RcloneTarget;
use crate::exec::script::shell_single_quote;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RcloneListFormat {
    PathSizeModified,
}

impl RcloneListFormat {
    const fn value(self) -> &'static str {
        match self {
            Self::PathSizeModified => "pst",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RcloneSeparator {
    Tab,
    Comma,
}

impl RcloneSeparator {
    const fn value(self) -> &'static str {
        match self {
            Self::Tab => "\t",
            Self::Comma => ",",
        }
    }
}

#[derive(bon::Builder)]
#[builder(
    builder_type(name = RcloneBuilder, vis = "pub"),
    start_fn(name = builder, vis = ""),
    finish_fn(name = finish, vis = ""),
    derive(Clone),
    state_mod(vis = "pub")
)]
struct RcloneSpec {
    #[builder(start_fn)]
    command: RcloneCommand,
    #[builder(field)]
    fast_list: bool,
    #[builder(field)]
    use_mmap: bool,
    #[builder(field)]
    dry_run: bool,
    #[builder(field)]
    check_first: bool,
    #[builder(field)]
    ignore_errors: bool,
    #[builder(field)]
    ignore_existing: bool,
    #[builder(field)]
    update: bool,
    #[builder(field)]
    inplace: bool,
    #[builder(field)]
    checksum: bool,
    #[builder(field)]
    progress: bool,
    #[builder(field)]
    recursive: bool,
    #[builder(field)]
    files_only: bool,
    source: Option<RcloneTarget>,
    destination: Option<RcloneTarget>,
    transfers: Option<u32>,
    checkers: Option<u32>,
    #[builder(into)]
    buffer_size: Option<String>,
    #[builder(into)]
    bwlimit: Option<String>,
    retries: Option<u32>,
    low_level_retries: Option<u32>,
    #[builder(into)]
    timeout: Option<String>,
    #[builder(into)]
    connect_timeout: Option<String>,
    #[builder(into)]
    retry_delay: Option<String>,
    #[builder(into)]
    log_file: Option<String>,
    #[builder(into)]
    log_level: Option<String>,
    #[builder(into)]
    stats: Option<String>,
    list_format: Option<RcloneListFormat>,
    separator: Option<RcloneSeparator>,
}

impl RcloneBuilder {
    pub fn new(command: RcloneCommand) -> Self {
        RcloneSpec::builder(command)
    }
}

impl<S: rclone_builder::State> RcloneBuilder<S> {
    pub fn fast_list(mut self) -> Self {
        self.fast_list = true;
        self
    }

    pub fn use_mmap(mut self) -> Self {
        self.use_mmap = true;
        self
    }

    pub fn dry_run(mut self) -> Self {
        self.dry_run = true;
        self
    }

    pub fn check_first(mut self) -> Self {
        self.check_first = true;
        self
    }

    pub fn ignore_errors(mut self) -> Self {
        self.ignore_errors = true;
        self
    }

    pub fn ignore_existing(mut self) -> Self {
        self.ignore_existing = true;
        self
    }

    pub fn update(mut self) -> Self {
        self.update = true;
        self
    }

    pub fn inplace(mut self) -> Self {
        self.inplace = true;
        self
    }

    /// Compare by checksum (`--checksum`) instead of size + mtime. Required for
    /// the migration VERIFY gate (`rclone check --checksum`).
    pub fn checksum(mut self) -> Self {
        self.checksum = true;
        self
    }

    /// Show a live progress meter (`--progress`), useful when streaming output
    /// to a UI instead of plain logs.
    pub fn progress(mut self) -> Self {
        self.progress = true;
        self
    }

    pub fn recursive(mut self) -> Self {
        self.recursive = true;
        self
    }

    pub fn files_only(mut self) -> Self {
        self.files_only = true;
        self
    }
}

impl<S: rclone_builder::IsComplete> RcloneBuilder<S> {
    pub fn build(&self) -> (Vec<String>, HashMap<String, String>) {
        self.clone().finish().build()
    }

    pub fn to_command_string(&self) -> String {
        self.clone().finish().to_command_string()
    }

    /// `env NAME=value… rclone <args>`: the program-and-arguments form every executor runs, so the
    /// remote credentials are never part of a shell script.
    pub fn to_env_command(&self) -> Vec<String> {
        self.clone().finish().to_env_command()
    }

    pub async fn execute(self, executor: &CommandExecutor) -> ExecResult<ExecOutput> {
        self.finish().execute(executor).await
    }

    pub async fn execute_cancelled(
        self,
        executor: &CommandExecutor,
        cancel: &CancellationToken,
    ) -> ExecResult<ExecOutput> {
        self.finish().execute_cancelled(executor, cancel).await
    }
}

impl RcloneSpec {
    pub fn build(&self) -> (Vec<String>, HashMap<String, String>) {
        let mut args = Vec::new();
        let mut envs = HashMap::new();

        args.push(self.command.as_str().to_string());

        if let Some(t) = self.transfers {
            args.push(format!("--transfers={}", t));
        }
        if let Some(c) = self.checkers {
            args.push(format!("--checkers={}", c));
        }
        if let Some(ref b) = self.buffer_size {
            args.push(format!("--buffer-size={}", b));
        }
        if let Some(ref bw) = self.bwlimit {
            args.push(format!("--bwlimit={}", bw));
        }
        if self.fast_list {
            args.push("--fast-list".to_string());
        }
        if self.use_mmap {
            args.push("--use-mmap".to_string());
        }

        if let Some(r) = self.retries {
            args.push(format!("--retries={}", r));
        }
        if let Some(lr) = self.low_level_retries {
            args.push(format!("--low-level-retries={}", lr));
        }
        if let Some(ref t) = self.timeout {
            args.push(format!("--timeout={}", t));
        }
        if let Some(ref ct) = self.connect_timeout {
            args.push(format!("--contimeout={}", ct));
        }
        if let Some(ref rd) = self.retry_delay {
            args.push(format!("--retry-delay={}", rd));
        }

        if self.dry_run {
            args.push("--dry-run".to_string());
        }
        if self.check_first {
            args.push("--check-first".to_string());
        }
        if self.ignore_errors {
            args.push("--ignore-errors".to_string());
        }
        if self.ignore_existing {
            args.push("--ignore-existing".to_string());
        }
        if self.update {
            args.push("--update".to_string());
        }
        if self.inplace {
            args.push("--inplace".to_string());
        }
        if self.checksum {
            args.push("--checksum".to_string());
        }

        if let Some(ref lf) = self.log_file {
            args.push(format!("--log-file={}", lf));
        }
        if let Some(ref ll) = self.log_level {
            args.push(format!("--log-level={}", ll));
        }
        if let Some(ref st) = self.stats {
            args.push(format!("--stats={}", st));
        }
        if self.progress {
            args.push("--progress".to_string());
        }

        if self.recursive {
            args.push("--recursive".into());
        }
        if self.files_only {
            args.push("--files-only".into());
        }
        if let Some(format) = self.list_format {
            args.push(format!("--format={}", format.value()));
        }
        if let Some(separator) = self.separator {
            args.push(format!("--separator={}", separator.value()));
        }

        if let Some(ref src) = self.source {
            let (target_path, target_envs) = src.compile("src");
            args.push(target_path);
            envs.extend(target_envs);
        }

        if let Some(ref dest) = self.destination {
            let (target_path, target_envs) = dest.compile("dest");
            args.push(target_path);
            envs.extend(target_envs);
        }

        (args, envs)
    }

    pub fn to_command_string(&self) -> String {
        let (args, envs) = self.build();
        let env_string = envs
            .into_iter()
            .map(|(k, v)| format!("{}={}", k, shell_single_quote(&v)))
            .collect::<Vec<String>>()
            .join(" ");

        // The whole string is handed to `sh -c`, so every argument token must be
        // single-quoted: a source/dest path or filter pattern containing a space
        // or shell metacharacter must not be able to split into extra tokens or
        // inject commands (Gate G2). Flags/values here are always single tokens
        // (e.g. `--transfers=4`, `remote:path`), so quoting each is faithful.
        let arg_string = args
            .iter()
            .map(|a| shell_single_quote(a))
            .collect::<Vec<String>>()
            .join(" ");

        if env_string.is_empty() {
            format!("rclone {}", arg_string)
        } else {
            format!("{} rclone {}", env_string, arg_string)
        }
    }

    /// `env NAME=value… rclone <args>`: the program-and-arguments form every executor runs, so the
    /// remote credentials are never part of a shell script.
    pub fn to_env_command(&self) -> Vec<String> {
        let (args, envs) = self.build();
        let mut envs: Vec<_> = envs.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
        envs.sort();
        let mut command = vec!["env".to_string()];
        command.extend(envs);
        command.push("rclone".to_string());
        command.extend(args);
        command
    }

    pub async fn execute(self, executor: &CommandExecutor) -> ExecResult<ExecOutput> {
        executor.run("env", &self.to_env_command()[1..]).await
    }

    pub async fn execute_cancelled(
        self,
        executor: &CommandExecutor,
        cancel: &CancellationToken,
    ) -> ExecResult<ExecOutput> {
        executor.run_cancelled("env", &self.to_env_command()[1..], cancel).await
    }
}

#[cfg(test)]
#[path = "builder_test.rs"]
mod tests;
