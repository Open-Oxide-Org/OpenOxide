use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Manage an OpenOxide panel from anywhere.
///
/// CI: set OPENOXIDE_URL and OPENOXIDE_TOKEN instead of logging in.
#[derive(Parser)]
#[command(name = "openoxide", version)]
pub struct Cli {
    /// Print JSON on stdout; everything else goes to stderr.
    #[arg(long, global = true)]
    pub json: bool,
    /// Use this saved context instead of the current one.
    #[arg(long, global = true)]
    pub context: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Save a panel URL and API token. The token is never a command line argument.
    Login {
        #[arg(long)]
        url: Option<String>,
        /// Read the token from stdin.
        #[arg(long)]
        token_stdin: bool,
        /// Context name; the panel's host name when left out.
        #[arg(long)]
        name: Option<String>,
    },
    /// Forget the current context's token.
    Logout,
    /// Show the user, workspace and scopes of the token.
    Whoami,
    /// Show the panel's version and who you are on it.
    Status,
    /// Switch between saved panels.
    #[command(subcommand)]
    Context(ContextCommand),
    #[command(subcommand)]
    Projects(ProjectCommand),
    #[command(subcommand)]
    Services(ServiceCommand),
    /// Deploy a service (id or project/environment/name).
    Deploy {
        service: String,
        /// Reuse it to make a rerun return the same deployment.
        #[arg(long)]
        request_id: Option<String>,
        #[command(flatten)]
        wait: WaitArgs,
    },
    #[command(subcommand)]
    Deployments(DeploymentCommand),
    /// Container logs of a service, or the build log of a deployment.
    Logs {
        #[arg(required_unless_present = "deployment", conflicts_with = "deployment")]
        service: Option<String>,
        #[arg(long)]
        deployment: Option<u64>,
        #[arg(short, long)]
        follow: bool,
        /// One container of a compose project or stack.
        #[arg(long, conflicts_with = "deployment")]
        container: Option<String>,
        /// A Swarm replica, by slot or task id.
        #[arg(long, conflicts_with = "deployment")]
        replica: Option<String>,
    },
    /// A service's environment variables.
    #[command(subcommand)]
    Env(EnvCommand),
    #[command(subcommand)]
    Domains(DomainCommand),
    #[command(subcommand)]
    Servers(ServerCommand),
    /// Backup rules of a service, and their runs.
    #[command(subcommand)]
    Backups(BackupCommand),
    /// What Docker has on a server (read-only).
    #[command(subcommand)]
    Docker(DockerCommand),
    #[command(subcommand)]
    Swarm(SwarmCommand),
    /// Run a panel command on the panel host (needs `openoxide-panel`).
    Panel {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(name = "reset-password", hide = true)]
    ResetPassword {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(name = "user:reset-password", hide = true)]
    UserResetPassword {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(name = "user:list", hide = true)]
    UserList {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(name = "server:list", hide = true)]
    ServerList {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Args)]
pub struct WaitArgs {
    /// Wait for it to finish.
    #[arg(long)]
    pub wait: bool,
    /// How long `--wait` waits, such as 90s, 15m or 1h.
    #[arg(long, default_value = "15m", value_parser = duration)]
    pub timeout: Duration,
}

fn duration(text: &str) -> Result<Duration, String> {
    let invalid = || format!("`{text}` is not a duration such as 90s, 15m or 1h");
    let split = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: u64 = number.parse().map_err(|_| invalid())?;
    let scale = match unit {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        _ => return Err(invalid()),
    };
    number.checked_mul(scale).map(Duration::from_secs).ok_or_else(invalid)
}

#[derive(Subcommand)]
pub enum ContextCommand {
    List,
    Use { name: String },
}

#[derive(Args)]
pub struct Confirm {
    /// Do not ask; required when stdin is not a terminal.
    #[arg(long)]
    pub yes: bool,
}

#[derive(Subcommand)]
pub enum ProjectCommand {
    List,
    /// By id, name or slug.
    Get {
        project: String,
    },
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    Delete {
        project: String,
        /// Also delete the project's services.
        #[arg(long)]
        cascade: bool,
        #[command(flatten)]
        confirm: Confirm,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ServiceKind {
    App,
    Compose,
    Database,
}

impl ServiceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Compose => "compose",
            Self::Database => "database",
        }
    }
}

#[derive(Subcommand)]
pub enum ServiceCommand {
    List {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        environment: Option<u64>,
        #[arg(long)]
        server: Option<u64>,
        #[arg(long)]
        name: Option<String>,
    },
    /// By id or project/environment/name.
    Get {
        service: String,
    },
    Create(Box<CreateService>),
    Restart {
        service: String,
    },
    Stop {
        service: String,
    },
    Delete {
        service: String,
        /// Also delete the service's volumes and their data.
        #[arg(long)]
        remove_volumes: bool,
        #[command(flatten)]
        confirm: Confirm,
    },
}

#[derive(Args)]
pub struct CreateService {
    #[arg(long)]
    pub project: String,
    #[arg(long)]
    pub name: String,
    #[arg(long, value_enum, default_value_t = ServiceKind::App)]
    pub kind: ServiceKind,
    #[arg(long)]
    pub environment: Option<u64>,
    #[arg(long)]
    pub server: Option<u64>,
    #[arg(long)]
    pub description: Option<String>,
    #[arg(long)]
    pub image: Option<String>,
    #[arg(long)]
    pub repo: Option<String>,
    #[arg(long)]
    pub branch: Option<String>,
    #[arg(long)]
    pub port: Option<i32>,
    #[arg(long)]
    pub build_type: Option<String>,
    #[arg(long)]
    pub db_kind: Option<String>,
    #[arg(long)]
    pub compose_file: Option<PathBuf>,
    /// Reuse it to make a rerun return the same service.
    #[arg(long)]
    pub request_id: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum DeploymentStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl DeploymentStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Subcommand)]
pub enum DeploymentCommand {
    List {
        #[arg(long)]
        service: Option<String>,
        #[arg(long, value_enum)]
        status: Option<DeploymentStatus>,
    },
    Get {
        id: u64,
    },
    Cancel {
        id: u64,
    },
    /// Deploy again what this earlier successful deployment ran.
    Rollback {
        id: u64,
        #[command(flatten)]
        wait: WaitArgs,
    },
}

#[derive(Subcommand)]
pub enum EnvCommand {
    /// Variable names.
    List { service: String },
    /// Values (needs the `secrets` scope).
    Get { service: String, key: Option<String> },
    Set {
        service: String,
        #[arg(required = true, value_name = "KEY=VALUE")]
        pairs: Vec<String>,
    },
    Unset {
        service: String,
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// Write the variables as `.env` text (needs the `secrets` scope).
    Pull {
        service: String,
        /// Stdout when left out.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Overwrite an existing file.
        #[command(flatten)]
        confirm: Confirm,
    },
    /// Set the variables of a `.env` file, keeping the ones it does not name.
    Push {
        service: String,
        #[arg(long, default_value = ".env")]
        file: PathBuf,
        /// Also remove variables the file does not name.
        #[arg(long)]
        replace: bool,
        #[command(flatten)]
        confirm: Confirm,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum CertificateType {
    None,
    Letsencrypt,
    Custom,
}

impl CertificateType {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Letsencrypt => "letsencrypt",
            Self::Custom => "custom",
        }
    }
}

#[derive(Subcommand)]
pub enum DomainCommand {
    List {
        service: String,
    },
    Add {
        service: String,
        host: String,
        #[arg(long)]
        path: Option<String>,
        /// The container port the domain routes to.
        #[arg(long)]
        port: Option<i32>,
        #[arg(long)]
        https: bool,
        #[arg(long, value_enum)]
        certificate: Option<CertificateType>,
        #[arg(long)]
        strip_path: bool,
    },
    /// By domain id, as `domains list` shows it.
    Remove {
        id: u64,
        #[command(flatten)]
        confirm: Confirm,
    },
}

#[derive(Subcommand)]
pub enum ServerCommand {
    List,
    /// By id or name.
    Get {
        server: String,
    },
    /// Install what the server needs, or join the setup already running.
    Setup {
        server: String,
        #[command(flatten)]
        wait: WaitArgs,
    },
}

#[derive(Subcommand)]
pub enum BackupCommand {
    /// The backup rules of a service (id or project/environment/name).
    List { service: String },
    /// Back up now, by backup id as `backups list` shows it.
    Run {
        id: u64,
        #[command(flatten)]
        wait: WaitArgs,
    },
    /// A backup's history, newest first.
    Runs { id: u64 },
}

#[derive(Args)]
pub struct OnServer {
    /// Server id or name.
    #[arg(long)]
    pub server: String,
}

#[derive(Subcommand)]
pub enum DockerCommand {
    /// Containers.
    Ps(OnServer),
    Images(OnServer),
    Volumes(OnServer),
    Networks(OnServer),
}

#[derive(Subcommand)]
pub enum SwarmCommand {
    /// The Swarm a server belongs to, with its nodes, as the panel last read it.
    Status(OnServer),
}
