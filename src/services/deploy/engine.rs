use base64::Engine as _;
use os::docker::DockerCli;

use super::error::DeployError;
use super::plan::ContainerPlan;
use super::retry;
use super::swarm::render::Mount;
use crate::models::Service;

#[derive(Clone, Copy)]
pub(super) enum Engine {
    Postgres,
    MySql,
    MariaDb,
    Mongo,
    Redis,
    LibSql,
}

impl Engine {
    pub(super) fn of(db_kind: Option<&str>, image: Option<&str>) -> Result<Self, String> {
        let kind = db_kind.filter(|kind| !kind.is_empty()).or(image).unwrap_or("postgres");
        let kind = kind.to_ascii_lowercase();
        [
            ("postgres", Self::Postgres),
            ("pgvector", Self::Postgres),
            ("mariadb", Self::MariaDb),
            ("mysql", Self::MySql),
            ("mongo", Self::Mongo),
            ("redis", Self::Redis),
            ("libsql", Self::LibSql),
        ]
        .into_iter()
        .find_map(|(name, engine)| kind.contains(name).then_some(engine))
        .ok_or_else(|| format!("Unsupported database engine: {kind}"))
    }

    pub(super) fn default_image(self) -> &'static str {
        match self {
            Self::Postgres => "postgres:18",
            Self::MySql => "mysql:8",
            Self::MariaDb => "mariadb:11",
            Self::Mongo => "mongo:8",
            Self::Redis => "redis:8",
            Self::LibSql => "ghcr.io/tursodatabase/libsql-server:v0.24.32",
        }
    }

    pub(super) fn port(self) -> u16 {
        match self {
            Self::Postgres => 5432,
            Self::MySql | Self::MariaDb => 3306,
            Self::Mongo => 27017,
            Self::Redis => 6379,
            Self::LibSql => 8080,
        }
    }

    /// Where the image keeps its data. For Postgres this is only a placeholder: the real path is
    /// read from the pulled image by [`with_postgres_data`] before a container is created.
    pub(super) fn data_path(self) -> &'static str {
        match self {
            Self::Postgres => PG_PARENT,
            Self::MySql | Self::MariaDb => "/var/lib/mysql",
            Self::Mongo => "/data/db",
            Self::Redis => "/data",
            Self::LibSql => "/var/lib/sqld",
        }
    }

    pub(super) fn env(self, user: Option<&str>, password: Option<&str>, name: Option<&str>) -> Vec<(String, String)> {
        let pair = |key: &str, value: Option<&str>| value.map(|value| (key.to_string(), value.to_string()));
        let pairs = match self {
            Self::Postgres => vec![
                pair("POSTGRES_USER", user),
                pair("POSTGRES_PASSWORD", password),
                pair("POSTGRES_DB", name),
            ],
            Self::MySql | Self::MariaDb => {
                let prefix = if matches!(self, Self::MySql) {
                    "MYSQL"
                } else {
                    "MARIADB"
                };
                // `root` already exists; asking the image to create it again fails the boot.
                let user = user.filter(|user| *user != "root");
                vec![
                    pair(&format!("{prefix}_ROOT_PASSWORD"), password),
                    pair(&format!("{prefix}_USER"), user),
                    pair(&format!("{prefix}_PASSWORD"), user.and(password)),
                    pair(&format!("{prefix}_DATABASE"), name),
                ]
            }
            Self::Mongo => vec![
                pair("MONGO_INITDB_ROOT_USERNAME", password.map(|_| user.unwrap_or("root"))),
                pair("MONGO_INITDB_ROOT_PASSWORD", password),
                pair("MONGO_INITDB_DATABASE", name),
            ],
            Self::Redis | Self::LibSql => Vec::new(),
        };
        pairs.into_iter().flatten().collect()
    }

    /// Variables of which the image needs at least one to initialise an empty data directory.
    pub(super) fn password_variables(self) -> &'static [&'static str] {
        match self {
            Self::Postgres => &[
                "POSTGRES_PASSWORD",
                "POSTGRES_PASSWORD_FILE",
                "POSTGRES_HOST_AUTH_METHOD",
            ],
            Self::MySql => &[
                "MYSQL_ROOT_PASSWORD",
                "MYSQL_ROOT_PASSWORD_FILE",
                "MYSQL_ALLOW_EMPTY_PASSWORD",
                "MYSQL_RANDOM_ROOT_PASSWORD",
            ],
            Self::MariaDb => &[
                "MARIADB_ROOT_PASSWORD",
                "MARIADB_ROOT_PASSWORD_FILE",
                "MARIADB_ROOT_PASSWORD_HASH",
                "MARIADB_ALLOW_EMPTY_ROOT_PASSWORD",
                "MARIADB_RANDOM_ROOT_PASSWORD",
                "MYSQL_ROOT_PASSWORD",
                "MYSQL_ALLOW_EMPTY_PASSWORD",
            ],
            Self::Mongo | Self::Redis | Self::LibSql => &[],
        }
    }

    /// A custom Redis command must not silently drop the password the service was given.
    pub(super) fn keep_auth(self, mut command: Vec<String>, password: Option<&str>) -> Vec<String> {
        let has_flag = command.iter().any(|word| word.starts_with("--requirepass"));
        if let (Self::Redis, Some(password), false) = (self, password, has_flag) {
            command.extend(["--requirepass".to_string(), password.to_string()]);
        }
        command
    }

    pub(super) fn command(self, password: Option<&str>) -> Vec<String> {
        if !matches!(self, Self::Redis) {
            return Vec::new();
        }
        let mut command: Vec<String> = ["redis-server", "--appendonly", "yes"].map(String::from).into();
        if let Some(password) = password {
            command.extend(["--requirepass".to_string(), password.to_string()]);
        }
        command
    }

    /// Adds the flags that make the database record slow queries. Anything the user set stays
    /// as written, and only images known to take these flags are touched.
    pub(super) fn with_query_insights(self, image: &str, mut command: Vec<String>) -> Vec<String> {
        let (program, images, flags): (_, &[&str], &[InsightFlag]) = match self {
            // A preload list on the command line replaces the image's own, which TimescaleDB,
            // Supabase and the like depend on.
            Self::Postgres => (
                "postgres",
                &["postgres", "pgvector/pgvector", "postgis/postgis"],
                &[InsightFlag::PreloadStatements],
            ),
            Self::Mongo => ("mongod", &["mongo"], &[InsightFlag::Profile, InsightFlag::SlowMs]),
            _ => return command,
        };
        let takes_flags = command
            .first()
            .is_none_or(|word| word == program || word.starts_with('-'));
        // A configuration file of the user's own may hold these settings, and flags would override it.
        let configured = command.iter().any(|word| {
            word == "-f" || word.starts_with("--config") || word.contains("config_file=") || word.starts_with("-D")
        });
        if !takes_flags || configured || !images.contains(&repository(image)) {
            return command;
        }
        let missing: Vec<_> = flags.iter().filter(|flag| !flag.is_set(&command)).collect();
        command.extend(missing.into_iter().flat_map(|flag| flag.args()).map(String::from));
        command
    }
}

#[derive(Clone, Copy)]
enum InsightFlag {
    PreloadStatements,
    Profile,
    SlowMs,
}

impl InsightFlag {
    fn args(self) -> [&'static str; 2] {
        match self {
            Self::PreloadStatements => ["-c", "shared_preload_libraries=pg_stat_statements"],
            Self::Profile => ["--profile", "1"],
            Self::SlowMs => ["--slowms", "100"],
        }
    }

    fn is_set(self, command: &[String]) -> bool {
        command.iter().any(|word| match self {
            // `-c name=`, `-cname=`, `--name=` and `--with-dashes=` all set it.
            Self::PreloadStatements => word
                .to_ascii_lowercase()
                .replace('-', "_")
                .contains("shared_preload_libraries"),
            Self::Profile | Self::SlowMs => word.split('=').next() == Some(self.args()[0]),
        })
    }
}

/// `image` without its registry host, `library/` namespace, tag and digest.
fn repository(image: &str) -> &str {
    let name = image.split('@').next().unwrap_or(image);
    let name = match name.split_once('/') {
        Some((host, rest)) if host.contains(['.', ':']) || host == "localhost" => rest,
        _ => name,
    };
    let name = name.split(':').next().unwrap_or(name);
    name.strip_prefix("library/").unwrap_or(name)
}

const PG_PARENT: &str = "/var/lib/postgresql";
const PG_DATA: &str = "/var/lib/postgresql/data";

/// `container` with its data directory mounted where its Postgres image keeps it.
pub(super) async fn with_postgres_data(docker: &DockerCli, container: &ContainerPlan) -> Result<ContainerPlan, String> {
    let path = postgres_data_path(docker, &container.image).await?;
    let mut located = container.clone();
    if let Some((source, target)) = &mut located.mount {
        for mount in located.swarm.iter_mut().flat_map(|swarm| &mut swarm.mounts) {
            if let Mount::Bind {
                source: from,
                target: to,
                ..
            } = mount
                && from == source
            {
                to.clone_from(&path);
            }
        }
        *target = path;
    }
    Ok(located)
}

/// The directory to persist for a Postgres image, from the `PGDATA` and `PG_MAJOR` it declares.
/// Fails rather than guessing, as a wrong mount leaves the database in a throwaway volume.
async fn postgres_data_path(docker: &DockerCli, image: &str) -> Result<String, String> {
    let inspected = retry::transient(|| async { docker.image(image).inspect().await })
        .await
        .map_err(|source| DeployError::PostgresImage {
            image: image.to_string(),
            source,
        })?;
    let declared = |name: &str| {
        inspected
            .config
            .env
            .iter()
            .find_map(|entry| entry.strip_prefix(name)?.strip_prefix('='))
    };

    if let Some(data) = declared("PGDATA").map(|data| data.trim_end_matches('/'))
        && data.starts_with('/')
    {
        let within = |dir: &str| {
            data.strip_prefix(dir)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        // The official image keeps its volume at `data` up to 17 and one level up from 18.
        return Ok(match () {
            () if within(PG_DATA) => PG_DATA,
            () if within(PG_PARENT) => PG_PARENT,
            () => data,
        }
        .to_string());
    }
    match declared("PG_MAJOR").and_then(|major| major.parse::<u32>().ok()) {
        Some(18..) => Ok(PG_PARENT.to_string()),
        Some(_) => Ok(PG_DATA.to_string()),
        None => Err(format!(
            "The image {image} declares neither PGDATA nor PG_MAJOR, so where it keeps its data is unknown. \
             Nothing was started. Use an official-based Postgres image, or one that sets PGDATA."
        )),
    }
}

pub const SQLD_NODES: [&str; 3] = ["standalone", "primary", "replica"];

/// The field and message to reject, so a replica is never left without a primary to follow.
pub fn sqld_error(node: &str, primary_url: Option<&str>) -> Option<(&'static str, String)> {
    let primary_url = primary_url.map(str::trim).filter(|url| !url.is_empty());
    if !SQLD_NODES.contains(&node) {
        return Some(("sqld_node", "Node must be primary, replica or standalone.".to_string()));
    }
    match (node == "replica", primary_url) {
        (true, None) => Some((
            "sqld_primary_url",
            "A replica needs the primary URL it follows.".to_string(),
        )),
        (false, Some(_)) => Some(("sqld_primary_url", "Only a replica follows a primary URL.".to_string())),
        _ => None,
    }
}

/// How `sqld` is started: the node role, its primary and the ports it listens on.
pub(super) struct Sqld<'a> {
    node: &'a str,
    primary_url: Option<&'a str>,
    namespaces: bool,
}

impl<'a> Sqld<'a> {
    pub(super) const GRPC_PORT: u16 = 5001;
    pub(super) const ADMIN_PORT: u16 = 5000;

    pub(super) fn of(service: &'a Service) -> Result<Self, String> {
        let primary_url = service
            .sqld_primary_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty());
        if let Some((_, error)) = sqld_error(&service.sqld_node, primary_url) {
            return Err(error);
        }
        Ok(Self {
            node: &service.sqld_node,
            primary_url,
            namespaces: service.enable_namespaces,
        })
    }

    pub(super) fn env(&self, user: Option<&str>, password: Option<&str>) -> Vec<(String, String)> {
        let mut env = vec![("SQLD_NODE".to_string(), self.node.to_string())];
        if let Some(url) = self.primary_url {
            env.push(("SQLD_PRIMARY_URL".to_string(), url.to_string()));
            // The image's entrypoint, which turns the line above into a flag, is replaced by `command`.
            env.push(("SQLD_PRIMARY_GRPC_URL".to_string(), url.to_string()));
        }
        if let Some(password) = password {
            let credentials = format!("{}:{password}", user.unwrap_or("admin"));
            env.push((
                "SQLD_HTTP_AUTH".to_string(),
                format!(
                    "basic:{}",
                    base64::engine::general_purpose::STANDARD.encode(credentials)
                ),
            ));
        }
        env
    }

    /// Run through a shell, as the image's entrypoint is replaced with `/bin/sh -c`.
    pub(super) fn command(&self, custom: Option<&str>, arguments: Option<&str>) -> Vec<String> {
        let mut line = custom.map(str::to_string).unwrap_or_else(|| {
            // sqld refuses to start when a replica is also told to serve replication.
            let grpc = match self.primary_url {
                Some(_) => String::new(),
                None => format!(" --grpc-listen-addr 0.0.0.0:{}", Self::GRPC_PORT),
            };
            format!(
                "sqld --db-path iku.db --http-listen-addr 0.0.0.0:8080{grpc} --admin-listen-addr 0.0.0.0:{}",
                Self::ADMIN_PORT
            )
        });
        if self.namespaces && !line.contains("--enable-namespaces") {
            line.push_str(" --enable-namespaces");
        }
        if let Some(arguments) = arguments {
            line.push(' ');
            line.push_str(arguments);
        }
        vec!["-c".to_string(), line]
    }
}
