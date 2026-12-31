use super::swarm;
use crate::host_files;
use agent_proto::EXEC_ALLOWED_PROGRAMS;
use serde::Deserialize;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Includes the `sbin` directories that hold `ufw`, `iptables` and `ss`.
const SCRIPT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const BIN_DIRS: [&str; 5] = ["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"];
// `docker system ...` stays out of the CLI list; anything the Engine API offers is reachable
// through the `unix_http` capability on the Docker socket instead.
const DOCKER_SUBCOMMANDS: [&str; 39] = [
    "ps",
    "run",
    "stop",
    "restart",
    "rm",
    "logs",
    "inspect",
    "network",
    "pull",
    "build",
    "stats",
    "compose",
    "exec",
    "images",
    "version",
    "info",
    "start",
    "kill",
    "pause",
    "unpause",
    "top",
    "port",
    "volume",
    "image",
    "container",
    "events",
    "tag",
    "create",
    "rename",
    "wait",
    "diff",
    "push",
    "login",
    "stack",
    "service",
    "swarm",
    "node",
    "secret",
    "config",
];
const GIT_SUBCOMMANDS: [&str; 7] = ["clone", "fetch", "checkout", "pull", "rev-parse", "init", "submodule"];
/// Variables `env` may not set, because they change which code runs or where Docker and git connect.
const ENV_DENIED_PREFIXES: [&str; 3] = ["LD_", "GIT_", "DOCKER_"];
const ENV_DENIED_NAMES: [&str; 6] = ["PATH", "HOME", "SHELL", "BASH_ENV", "ENV", "IFS"];
const RCLONE_SUBCOMMANDS: [&str; 6] = ["version", "lsf", "delete", "cat", "rcat", "copyto"];
const RCLONE_FLAGS: [&str; 20] = [
    "files-only",
    "format",
    "separator",
    "retries",
    "low-level-retries",
    "timeout",
    "contimeout",
    "retry-delay",
    "transfers",
    "checkers",
    "stats",
    "log-level",
    "fast-list",
    "use-mmap",
    "check-first",
    "ignore-existing",
    "inplace",
    "checksum",
    "bwlimit",
    "buffer-size",
];
/// Backends the panel configures through `RCLONE_CONFIG_{SRC,DEST}_*`; `local` and wrappers like `alias`
/// are left out so a remote cannot reach files outside the allowed roots.
const RCLONE_REMOTE_TYPES: [&str; 9] = [
    "s3",
    "sftp",
    "ftp",
    "b2",
    "google cloud storage",
    "azureblob",
    "webdav",
    "dropbox",
    "drive",
];
/// Read-only inspection of a certificate or key piped through stdin; no file arguments exist.
const OPENSSL_SUBCOMMANDS: [&str; 2] = ["x509", "pkey"];
const OPENSSL_FLAGS: [&str; 9] = [
    "-noout",
    "-enddate",
    "-pubkey",
    "-pubout",
    "-subject",
    "-issuer",
    "-dates",
    "-serial",
    "-fingerprint",
];
/// Modes `install` may give a new file.
const FILE_MODES: [&str; 4] = ["0600", "0644", "0700", "0755"];
const MAX_ARGS: usize = 128;
const MAX_ARG_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct Policy {
    /// `tee`, `install`, `dd` and `mv` may only write beneath these prefixes.
    pub tee_prefixes: Vec<PathBuf>,
    /// The `fs` capability (read, atomic write, list) is confined to these roots.
    pub fs_roots: Vec<PathBuf>,
    /// Unix sockets `unix_http` may talk to (the Docker Engine API lives on the first).
    pub unix_sockets: Vec<PathBuf>,
    /// Where allow-listed programs are looked up.
    pub bin_dirs: Vec<PathBuf>,
    /// The agent's own state, which no file operation may change or remove.
    pub protected: Vec<PathBuf>,
}

/// The files of the agent's data directory that decide who it is and which build it keeps.
pub fn protected_files(data_dir: &Path) -> Vec<PathBuf> {
    ["identity.key", "identity.pub", "update.confirmed"]
        .map(|name| data_dir.join(name))
        .to_vec()
}

impl Default for Policy {
    fn default() -> Self {
        let roots: Vec<PathBuf> = vec!["/opt/openoxide".into(), "/var/lib/openoxide".into()];
        Self {
            tee_prefixes: roots.clone(),
            fs_roots: roots,
            unix_sockets: vec!["/var/run/docker.sock".into(), "/run/docker.sock".into()],
            bin_dirs: BIN_DIRS.iter().map(PathBuf::from).collect(),
            protected: protected_files(Path::new("/var/lib/openoxide")),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ExecRequest {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    #[serde(deserialize_with = "text_bytes")]
    pub stdin: Option<Vec<u8>>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Working directory; must resolve inside `Policy::fs_roots`.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Forward output as `emit_chunk` frames instead of buffering it (Invoke only).
    #[serde(default)]
    pub stream: bool,
}

/// JSON requests carry stdin as text; over gRPC it is already bytes.
fn text_bytes<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<u8>>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.map(String::into_bytes))
}

#[derive(Debug)]
pub struct ExecOutput {
    pub exit: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug)]
pub enum ExecError {
    Denied(String),
    Timeout,
    Spawn(String),
    /// The program was never started, so running the same command again is safe.
    NotStarted(String),
    Limit,
    Cancelled,
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied(m) => write!(f, "denied: {m}"),
            Self::Timeout => write!(f, "timeout"),
            Self::Spawn(m) | Self::NotStarted(m) => write!(f, "spawn: {m}"),
            Self::Limit => write!(f, "output limit exceeded"),
            Self::Cancelled => write!(f, "cancelled"),
        }
    }
}

/// `path` must be absolute, free of `..`, and lead to a writable prefix once its symlinks are
/// followed; `strictly` also refuses the prefix itself.
fn inside_prefixes(policy: &Policy, program: &str, path: &str, strictly: bool) -> Result<(), ExecError> {
    let p = Path::new(path);
    let clean = p.is_absolute() && !p.components().any(|c| matches!(c, std::path::Component::ParentDir));
    let allowed = clean
        && policy
            .tee_prefixes
            .iter()
            .any(|pre| p.starts_with(pre) && !(strictly && p == pre.as_path()));
    // `rm` removes a link rather than what it leads to, unless a trailing slash sends it through.
    let follows = program != "rm" || path.ends_with('/');
    let real = allowed.then(|| leads_to(p, follows)).flatten();
    let inside = real.as_deref().is_some_and(|real| {
        policy
            .tee_prefixes
            .iter()
            .filter_map(|prefix| host_files::resolve(prefix).ok())
            .any(|prefix| real.starts_with(&prefix) && !(strictly && real == prefix))
    });
    // Removing or extracting over a folder reaches what it holds.
    let whole_folder = matches!(program, "rm" | "tar" | "unzip");
    if !inside {
        return Err(ExecError::Denied(format!(
            "{program} path `{path}` is outside the allowed prefixes"
        )));
    }
    if real.is_some_and(|real| is_protected(policy, &real, whole_folder)) {
        return Err(ExecError::Denied(format!(
            "{program} path `{path}` belongs to the agent itself"
        )));
    }
    Ok(())
}

/// Where `path` really is; without `follows`, its last name is left as it is. `None` for a link
/// that cannot be followed.
fn leads_to(path: &Path, follows: bool) -> Option<PathBuf> {
    if follows {
        return host_files::resolve(path).ok();
    }
    Some(host_files::resolve(path.parent()?).ok()?.join(path.file_name()?))
}

/// Whether the resolved `real` is one of the agent's own files or, with `holding`, a folder of them.
pub(crate) fn is_protected(policy: &Policy, real: &Path, holding: bool) -> bool {
    policy
        .protected
        .iter()
        .filter_map(|file| host_files::resolve(file).ok())
        .any(|file| real == file || (holding && file.starts_with(real)))
}

/// A path beneath the writable prefixes that is not itself a symlink; unlike `tee`, the programs
/// using it can set a mode or replace a file.
fn writable_file(policy: &Policy, program: &str, path: &str) -> Result<(), ExecError> {
    inside_prefixes(policy, program, path, true)?;
    if Path::new(path).symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
        return Err(ExecError::Denied(format!("{program} path `{path}` is a symlink")));
    }
    Ok(())
}

/// The variables `env` sets, and the request they apply to when there is one.
pub type EnvSplit = (Vec<(String, String)>, Option<ExecRequest>);

/// Splits `env NAME=value… <program> <args>…` into its variables and the request they apply to.
/// The wrapped program is validated like any other, so `env` never widens what may run.
pub fn split_env(req: &ExecRequest) -> Result<EnvSplit, ExecError> {
    if req.program != "env" {
        return Ok((Vec::new(), None));
    }
    let mut vars = Vec::new();
    let mut rest = req.args.iter();
    let program = loop {
        let Some(arg) = rest.next() else {
            return Err(ExecError::Denied("env needs a program to run".into()));
        };
        let Some((name, value)) = arg.split_once('=') else {
            break arg.clone();
        };
        rclone_variable(name, value)?;
        let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid
            || ENV_DENIED_NAMES.contains(&name)
            || ENV_DENIED_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        {
            return Err(ExecError::Denied(format!(
                "environment variable `{name}` is not allowed"
            )));
        }
        vars.push((name.to_string(), value.to_string()));
    };
    if program == "env" {
        return Err(ExecError::Denied("env cannot run env".into()));
    }
    let inner = ExecRequest {
        program,
        args: rest.cloned().collect(),
        stdin: req.stdin.clone(),
        timeout_ms: req.timeout_ms,
        cwd: req.cwd.clone(),
        stream: req.stream,
    };
    Ok((vars, Some(inner)))
}

fn host_binary(policy: &Policy, program: &str) -> Option<PathBuf> {
    policy.bin_dirs.iter().map(|d| d.join(program)).find(|p| p.is_file())
}

/// Checks the request against the allow-list and resolves the program on the host.
pub fn validate(policy: &Policy, req: &ExecRequest) -> Result<PathBuf, ExecError> {
    if let (_, Some(inner)) = split_env(req)? {
        return validate(policy, &inner);
    }
    let program = req.program.as_str();
    if !EXEC_ALLOWED_PROGRAMS.contains(&program) {
        return Err(ExecError::Denied(format!("program `{program}` is not allow-listed")));
    }
    if req.args.len() > MAX_ARGS || req.args.iter().map(|a| a.len() + 1).sum::<usize>() > MAX_ARG_BYTES {
        return Err(ExecError::Denied("too many or too long arguments".into()));
    }
    if req.args.iter().any(|a| a.contains('\0')) {
        return Err(ExecError::Denied("NUL in argument".into()));
    }
    let sub = match program {
        "git" => git_subcommand(policy, &req.args)?,
        _ => req.args.first().map(String::as_str).unwrap_or(""),
    };
    match program {
        "docker" if !DOCKER_SUBCOMMANDS.contains(&sub) => {
            return Err(ExecError::Denied(format!(
                "docker subcommand `{sub}` is not allow-listed"
            )));
        }
        "docker" if sub == "stack" => swarm::stack_args(policy, &req.args[1..])?,
        "docker" if sub == "swarm" => swarm::swarm_args(&req.args[1..])?,
        "docker" if sub == "node" => swarm::node_args(&req.args[1..])?,
        "docker" if sub == "secret" || sub == "config" => swarm::payload_args(policy, sub, &req.args[1..])?,
        "docker" if sub == "service" => swarm::service_args(&req.args[1..])?,
        "git" if !GIT_SUBCOMMANDS.contains(&sub) => {
            return Err(ExecError::Denied(format!("git subcommand `{sub}` is not allow-listed")));
        }
        "git" if sub == "submodule" && !git_submodule_update(&req.args, sub) => {
            return Err(ExecError::Denied("git submodule only supports `update`".into()));
        }
        "env" => return Err(ExecError::Denied("env needs a program to run".into())),
        "nixpacks" | "pack" if sub != "build" => {
            return Err(ExecError::Denied(format!("{program} only builds")));
        }
        "railpack" => match req.args.as_slice() {
            [prepare, ..] if prepare == "prepare" => {
                if let Some(at) = req.args.iter().position(|a| a == "--plan-out") {
                    let out = req.args.get(at + 1).map(String::as_str).unwrap_or("");
                    inside_prefixes(policy, "railpack", out, false)?;
                }
            }
            _ => return Err(ExecError::Denied("railpack only prepares a build plan".into())),
        },
        "rclone" => rclone_args(policy, &req.args)?,
        "openssl" => openssl_args(&req.args)?,
        "tee" => {
            for path in req.args.iter().filter(|a| !a.starts_with('-')) {
                inside_prefixes(policy, "tee", path, false)?;
            }
        }
        "install" => match req.args.as_slice() {
            [m, mode, source, path] if m == "-m" && FILE_MODES.contains(&mode.as_str()) && source == "/dev/null" => {
                writable_file(policy, "install", path)?;
            }
            _ => {
                return Err(ExecError::Denied(
                    "install only creates an empty file: -m <mode> /dev/null <path>".into(),
                ));
            }
        },
        "dd" => match req.args.as_slice() {
            [of, status] if of.starts_with("of=") && status == "status=none" => {
                writable_file(policy, "dd", &of["of=".len()..])?;
            }
            _ => return Err(ExecError::Denied("dd only writes stdin: of=<path> status=none".into())),
        },
        "mv" => match req.args.as_slice() {
            [f, from, to] if f == "-f" => {
                writable_file(policy, "mv", from)?;
                writable_file(policy, "mv", to)?;
            }
            _ => return Err(ExecError::Denied("mv only renames one file: -f <from> <to>".into())),
        },
        "tar" => match req.args.as_slice() {
            [flags, archive, c, dir] if ["-xf", "-xzf"].contains(&flags.as_str()) && c == "-C" => {
                inside_prefixes(policy, "tar", archive, false)?;
                inside_prefixes(policy, "tar", dir, false)?;
            }
            _ => {
                return Err(ExecError::Denied(
                    "tar only extracts: -xf|-xzf <archive> -C <dir>".into(),
                ));
            }
        },
        "unzip" => match req.args.as_slice() {
            [o, q, archive, d, dir] if o == "-o" && q == "-q" && d == "-d" => {
                inside_prefixes(policy, "unzip", archive, false)?;
                inside_prefixes(policy, "unzip", dir, false)?;
            }
            _ => {
                return Err(ExecError::Denied(
                    "unzip only extracts: -o -q <archive> -d <dir>".into(),
                ));
            }
        },
        "rm" => match req.args.as_slice() {
            [flags, path] if ["-f", "-rf"].contains(&flags.as_str()) => {
                inside_prefixes(policy, "rm", path, true)?;
            }
            _ => return Err(ExecError::Denied("rm only removes one path: -f|-rf <path>".into())),
        },
        _ => {}
    }
    host_binary(policy, program).ok_or_else(|| ExecError::Spawn(format!("`{program}` not found")))
}

/// `rclone` may only talk to the panel's `src_*`/`dest_*` remotes, plus one local file for `copyto`
/// inside the allowed prefixes; every flag is on a fixed list so no config, log or command option slips in.
fn rclone_args(policy: &Policy, args: &[String]) -> Result<(), ExecError> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    if !RCLONE_SUBCOMMANDS.contains(&sub) {
        return Err(ExecError::Denied(format!(
            "rclone subcommand `{sub}` is not allow-listed"
        )));
    }
    for arg in &args[1..] {
        if let Some(flag) = arg.strip_prefix("--") {
            let name = flag.split('=').next().unwrap_or_default();
            if !RCLONE_FLAGS.contains(&name) {
                return Err(ExecError::Denied(format!("rclone flag `--{name}` is not allowed")));
            }
        } else if arg.starts_with('-') {
            return Err(ExecError::Denied(format!("rclone option `{arg}` is not allowed")));
        } else if arg
            .split_once(':')
            .is_some_and(|(remote, _)| rclone_remote_name(remote))
        {
            continue;
        } else if sub == "copyto" {
            inside_prefixes(policy, "rclone", arg, false)?;
        } else {
            return Err(ExecError::Denied(format!(
                "rclone target `{arg}` is not a configured remote"
            )));
        }
    }
    Ok(())
}

fn rclone_remote_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("src_").or_else(|| name.strip_prefix("dest_")) else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `RCLONE_*` variables are limited to the remote definitions, minus keys that run commands or
/// switch to a backend that reads local files.
fn rclone_variable(name: &str, value: &str) -> Result<(), ExecError> {
    if !name.starts_with("RCLONE_") {
        return Ok(());
    }
    let remote = name
        .strip_prefix("RCLONE_CONFIG_SRC_")
        .or_else(|| name.strip_prefix("RCLONE_CONFIG_DEST_"));
    let denied = match remote {
        None => true,
        Some(key) => key.contains("COMMAND") || key.ends_with("_SSH") || key == "SSH",
    };
    let wrong_type = name.ends_with("_TYPE") && !RCLONE_REMOTE_TYPES.contains(&value);
    if denied || wrong_type {
        return Err(ExecError::Denied(format!(
            "environment variable `{name}` is not allowed"
        )));
    }
    Ok(())
}

fn openssl_args(args: &[String]) -> Result<(), ExecError> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    if sub == "version" && args.len() == 1 {
        return Ok(());
    }
    if !OPENSSL_SUBCOMMANDS.contains(&sub) {
        return Err(ExecError::Denied(format!(
            "openssl subcommand `{sub}` is not allow-listed"
        )));
    }
    match args[1..].iter().find(|a| !OPENSSL_FLAGS.contains(&a.as_str())) {
        Some(arg) => Err(ExecError::Denied(format!(
            "openssl only reads stdin; argument `{arg}` is not allowed"
        ))),
        None => Ok(()),
    }
}

/// Global git options accepted before the subcommand: the pair the panel uses to work in an existing
/// checkout (`-c safe.directory=<dir> -C <dir>`, `<dir>` inside the allowed roots) and the one
/// credential setting a clone, fetch, pull or submodule update carries (`-c http.extraHeader=<token header>`
/// or `-c core.sshCommand=ssh -i '<key inside the allowed roots>' …`).
fn git_subcommand<'a>(policy: &Policy, args: &'a [String]) -> Result<&'a str, ExecError> {
    let mut at = 0;
    let (mut safe_directory, mut change_dir, mut credential) = (None, None, false);
    while let Some(flag) = args.get(at).map(String::as_str) {
        match flag {
            "-c" => {
                let setting = args.get(at + 1).map(String::as_str).unwrap_or("");
                if let Some(dir) = setting.strip_prefix("safe.directory=") {
                    if safe_directory.replace(dir).is_some() {
                        return Err(ExecError::Denied("duplicate git safe.directory".into()));
                    }
                } else if !credential && git_credential(policy, setting) {
                    credential = true;
                } else {
                    return Err(ExecError::Denied(
                        "git `-c` is only allowed as safe.directory for `-C` or a repository credential".into(),
                    ));
                }
                at += 2;
            }
            "-C" => {
                let Some(dir) = args.get(at + 1) else {
                    return Err(ExecError::Denied("incomplete git repository options".into()));
                };
                if change_dir.replace(dir.as_str()).is_some() {
                    return Err(ExecError::Denied("duplicate git -C".into()));
                }
                at += 2;
            }
            _ => break,
        }
    }
    if safe_directory != change_dir {
        return Err(ExecError::Denied(
            "git `-c` is only allowed as safe.directory for `-C`".into(),
        ));
    }
    if let Some(dir) = change_dir
        && !is_inside(Path::new(dir), &policy.fs_roots)
    {
        return Err(ExecError::Denied(format!(
            "git directory `{dir}` is outside the allowed roots"
        )));
    }
    args.get(at)
        .map(String::as_str)
        .ok_or_else(|| ExecError::Denied("incomplete git repository options".into()))
}

/// An `Authorization` header for HTTPS remotes, or the deploy key the panel wrote under the allowed roots.
fn git_credential(policy: &Policy, setting: &str) -> bool {
    if let Some(header) = setting.strip_prefix("http.extraHeader=") {
        let value = header
            .strip_prefix("Authorization: Bearer ")
            .or_else(|| header.strip_prefix("Authorization: Basic "));
        return value.is_some_and(|v| !v.is_empty() && !v.contains(['\n', '\r']));
    }
    let Some(rest) = setting.strip_prefix("core.sshCommand=ssh -i '") else {
        return false;
    };
    let Some(key) = rest.strip_suffix("' -o StrictHostKeyChecking=accept-new") else {
        return false;
    };
    !key.contains('\'') && is_inside(Path::new(key), &policy.fs_roots)
}

/// `git submodule update …`, the only submodule action the deploy needs.
fn git_submodule_update(args: &[String], sub: &str) -> bool {
    args.iter()
        .position(|a| a == sub)
        .and_then(|at| args.get(at + 1))
        .is_some_and(|action| action == "update")
}

/// Lexically inside a root and, when the path exists, still inside it after resolving symlinks.
pub(super) fn is_inside(path: &Path, roots: &[PathBuf]) -> bool {
    let clean = path.is_absolute() && !path.components().any(|c| matches!(c, std::path::Component::ParentDir));
    if !clean || !roots.iter().any(|root| path.starts_with(root)) {
        return false;
    }
    match path.canonicalize() {
        Ok(real) => roots
            .iter()
            .filter_map(|root| root.canonicalize().ok())
            .any(|root| real.starts_with(root)),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Which pipe a streamed chunk came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pipe {
    Stdout,
    Stderr,
}

/// Receives live output; returning `false` or `cancelled() == true` kills the process group.
pub trait Sink {
    /// Told when the command must be over, so that a `chunk` which waits never waits past it.
    fn set_deadline(&mut self, _deadline: Instant) {}
    fn chunk(&mut self, pipe: Pipe, data: &[u8]) -> bool;
    fn cancelled(&self) -> bool {
        false
    }
}

/// Kills the whole process group when dropped before the child was reaped, so a cancelled
/// or panicking caller can never leak a subprocess.
struct GroupGuard {
    pid: i32,
    child: std::process::Child,
    reaped: bool,
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        // No `try_wait` here: it would reap an exited leader and leave its children holding the pipes.
        if !self.reaped {
            unsafe { libc::kill(-self.pid, libc::SIGKILL) };
            let _ = self.child.wait();
        }
    }
}

/// Runs an allow-listed program (no shell) and buffers its output, killing its process group
/// at the deadline.
pub fn run(policy: &Policy, req: &ExecRequest, timeout: Duration, max_output: usize) -> Result<ExecOutput, ExecError> {
    run_cancellable(policy, req, timeout, max_output, &|| false)
}

/// Like [`run`], also killing the process group once `cancelled` returns true.
pub fn run_cancellable(
    policy: &Policy,
    req: &ExecRequest,
    timeout: Duration,
    max_output: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<ExecOutput, ExecError> {
    struct Buffer<'a> {
        cancelled: &'a dyn Fn() -> bool,
        out: Vec<u8>,
        err: Vec<u8>,
        max: usize,
        over: bool,
    }
    impl Sink for Buffer<'_> {
        fn cancelled(&self) -> bool {
            (self.cancelled)()
        }
        fn chunk(&mut self, pipe: Pipe, data: &[u8]) -> bool {
            let (buf, other) = match pipe {
                Pipe::Stdout => (&mut self.out, self.err.len()),
                Pipe::Stderr => (&mut self.err, self.out.len()),
            };
            if buf.len() + other + data.len() > self.max {
                self.over = true;
                return false;
            }
            buf.extend_from_slice(data);
            true
        }
    }
    let mut buffer = Buffer {
        cancelled,
        out: Vec::new(),
        err: Vec::new(),
        max: max_output,
        over: false,
    };
    let result = run_streaming(policy, req, timeout, &mut buffer);
    if buffer.over {
        return Err(ExecError::Limit);
    }
    let exit = result?;
    Ok(ExecOutput {
        exit,
        stdout: buffer.out,
        stderr: buffer.err,
    })
}

/// Like [`run`] but forwards output as it arrives. One thread moves all three pipes, so a slow
/// sink back-pressures the child, and nothing is left waiting on a descendant that kept them open.
pub fn run_streaming(
    policy: &Policy,
    req: &ExecRequest,
    timeout: Duration,
    sink: &mut dyn Sink,
) -> Result<i32, ExecError> {
    let (env, inner) = split_env(req)?;
    let req = inner.as_ref().unwrap_or(req);
    let path = validate(policy, req)?;
    let mut cwd_path = None;
    if let Some(cwd) = &req.cwd {
        let real = Path::new(cwd)
            .canonicalize()
            .map_err(|e| ExecError::Denied(format!("cwd `{cwd}`: {e}")))?;
        let inside = policy
            .fs_roots
            .iter()
            .filter_map(|r| r.canonicalize().ok())
            .any(|r| real.starts_with(r));
        if !inside {
            return Err(ExecError::Denied(format!("cwd `{cwd}` is outside the allowed roots")));
        }
        cwd_path = Some(real);
    }
    let mut cmd = Command::new(path);
    if let Some(real) = cwd_path {
        cmd.current_dir(real);
    }
    cmd.args(&req.args)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_TERMINAL_PROMPT", "0")
        // No TTY: ask tools to flush line by line and print plain progress.
        .env("GIT_FLUSH", "1")
        .env("BUILDKIT_PROGRESS", "plain")
        .env("DOCKER_CLI_HINTS", "false")
        .env("COMPOSE_PROGRESS", "plain")
        .process_group(0);
    for key in ["HOME", "DOCKER_HOST", "DOCKER_CONFIG"] {
        if let Ok(v) = std::env::var(key) {
            cmd.env(key, v);
        }
    }
    cmd.envs(env);
    drive(cmd, req.stdin.as_deref(), timeout, sink)
}

/// Runs a `/bin/sh` script the panel built, with the same streaming, deadline and process-group
/// handling as an allow-listed program. The caller decides whether shells are allowed at all.
pub fn run_script(
    script: &str,
    stdin: Option<&[u8]>,
    timeout: Duration,
    sink: &mut dyn Sink,
) -> Result<i32, ExecError> {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(script)
        .env_clear()
        .env("PATH", SCRIPT_PATH)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .process_group(0);
    for key in ["HOME", "DOCKER_HOST", "DOCKER_CONFIG"] {
        if let Ok(v) = std::env::var(key) {
            cmd.env(key, v);
        }
    }
    drive(cmd, stdin, timeout, sink)
}

/// Feeds and drains a command in its own process group until it exits, times out or is cancelled.
fn drive(mut cmd: Command, stdin: Option<&[u8]>, timeout: Duration, sink: &mut dyn Sink) -> Result<i32, ExecError> {
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| ExecError::NotStarted(e.to_string()))?;
    let pid = child.id() as i32;
    let mut pipes = Pipes::new(&mut child, stdin);
    let mut guard = GroupGuard {
        pid,
        child,
        reaped: false,
    };
    let io = |e: std::io::Error| ExecError::Spawn(e.to_string());
    pipes.set_nonblocking().map_err(io)?;

    let deadline = Instant::now() + timeout;
    sink.set_deadline(deadline);
    let expired = |sink: &dyn Sink| {
        if sink.cancelled() {
            Some(ExecError::Cancelled)
        } else if Instant::now() >= deadline {
            Some(ExecError::Timeout)
        } else {
            None
        }
    };
    let mut buf = [0u8; 16 * 1024];
    while pipes.open() {
        pipes.wait(Duration::from_millis(5)).map_err(io)?;
        pipes.feed();
        for pipe in [Pipe::Stdout, Pipe::Stderr] {
            if let Some(n) = pipes.read(pipe, &mut buf)
                && !sink.chunk(pipe, &buf[..n])
            {
                // Dropping the guard kills the group.
                return Err(expired(sink).unwrap_or(ExecError::Limit));
            }
        }
        if let Some(error) = expired(sink) {
            return Err(error);
        }
    }
    // Both pipes closed: the child is finishing; wait for the exit status.
    loop {
        if let Some(status) = guard.child.try_wait().map_err(io)? {
            guard.reaped = true;
            return Ok(status.code().unwrap_or(-1));
        }
        if let Some(error) = expired(sink) {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The parent's ends of a child's pipes, all non-blocking.
struct Pipes<'a> {
    stdin: Option<(std::process::ChildStdin, &'a [u8])>,
    stdout: Option<std::process::ChildStdout>,
    stderr: Option<std::process::ChildStderr>,
}

impl<'a> Pipes<'a> {
    fn new(child: &mut std::process::Child, input: Option<&'a [u8]>) -> Self {
        Self {
            stdin: child.stdin.take().zip(input),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
        }
    }

    fn descriptors(&self) -> [libc::pollfd; 3] {
        let entry = |fd: Option<i32>, events| libc::pollfd {
            fd: fd.unwrap_or(-1),
            events,
            revents: 0,
        };
        [
            entry(self.stdin.as_ref().map(|(pipe, _)| pipe.as_raw_fd()), libc::POLLOUT),
            entry(self.stdout.as_ref().map(AsRawFd::as_raw_fd), libc::POLLIN),
            entry(self.stderr.as_ref().map(AsRawFd::as_raw_fd), libc::POLLIN),
        ]
    }

    fn set_nonblocking(&self) -> std::io::Result<()> {
        for fd in self.descriptors().iter().map(|entry| entry.fd).filter(|fd| *fd >= 0) {
            // SAFETY: flag changes on a descriptor `self` owns.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn open(&self) -> bool {
        self.stdout.is_some() || self.stderr.is_some()
    }

    fn wait(&self, limit: Duration) -> std::io::Result<()> {
        let mut entries = self.descriptors();
        // SAFETY: `entries` outlives the call and its length is passed with it.
        let ready = unsafe { libc::poll(entries.as_mut_ptr(), entries.len() as _, limit.as_millis() as i32) };
        let error = std::io::Error::last_os_error();
        if ready < 0 && error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
        Ok(())
    }

    /// Writes what the child will take now, closing its input once it has everything.
    fn feed(&mut self) {
        let Some((pipe, rest)) = &mut self.stdin else { return };
        match pipe.write(rest) {
            Ok(n) => *rest = &rest[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => *rest = &[],
        }
        if rest.is_empty() {
            self.stdin = None;
        }
    }

    fn read(&mut self, pipe: Pipe, buf: &mut [u8]) -> Option<usize> {
        let result = match pipe {
            Pipe::Stdout => self.stdout.as_mut()?.read(buf),
            Pipe::Stderr => self.stderr.as_mut()?.read(buf),
        };
        match result {
            Ok(n) if n > 0 => Some(n),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                None
            }
            _ => {
                match pipe {
                    Pipe::Stdout => self.stdout = None,
                    Pipe::Stderr => self.stderr = None,
                }
                None
            }
        }
    }
}
