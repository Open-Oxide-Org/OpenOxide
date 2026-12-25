//! Which database a container runs and how to sign in to it, read from how it was started.
//! Credentials stay in memory: nothing here is serialized or logged.

use std::collections::BTreeMap;

use base64::Engine as _;
use os::docker::ContainerInspect;

use super::{DbEngine, DbTarget};

/// The engine whose wire protocol and sign-in an image speaks. Names are matched whole, so helpers
/// such as `mongo-express` or `postgres-exporter` are not databases.
pub fn image_engine(image: &str) -> Option<DbEngine> {
    let reference = image.split('@').next()?.to_ascii_lowercase();
    let mut segments = reference.rsplit('/');
    let name = segments.next()?.split(':').next()?;
    // Only needed where the name alone says too little, so mirrors and private registries still match.
    let namespace = segments.next().unwrap_or_default();
    Some(match (namespace, name) {
        (
            _,
            "postgres" | "postgresql" | "postgresql-repmgr" | "postgis" | "pgvector" | "pgvecto-rs" | "vchord-postgres"
            | "pgroonga" | "paradedb" | "timescaledb" | "timescaledb-ha" | "pgautoupgrade",
        )
        | ("citusdata", "citus") => DbEngine::Postgres,
        (_, "mysql" | "mysql-server" | "percona" | "percona-server" | "percona-xtradb-cluster")
        | ("mysql", "community-server") => DbEngine::MySql,
        (_, "mariadb" | "mariadb-galera") | ("mariadb", "server") => DbEngine::MariaDb,
        (
            _,
            "mongo" | "mongodb" | "mongodb-community-server" | "mongodb-enterprise-server" | "percona-server-mongodb",
        ) => DbEngine::MongoDb,
        (_, "redis" | "redis-stack" | "redis-stack-server" | "redismod" | "valkey" | "keydb")
        | ("dragonflydb", "dragonfly") => DbEngine::Redis,
        (_, "libsql-server" | "sqld") => DbEngine::LibSql,
        _ => return None,
    })
}

fn port(engine: DbEngine) -> u16 {
    match engine {
        DbEngine::Postgres => 5432,
        DbEngine::MySql | DbEngine::MariaDb => 3306,
        DbEngine::MongoDb => 27017,
        DbEngine::Redis => 6379,
        DbEngine::LibSql => 8080,
    }
}

/// How to sign in to a running database container, from what it was started with. The host is left to
/// the caller, which knows how the server reaches the container.
pub fn container_target(engine: DbEngine, inspect: &ContainerInspect) -> DbTarget {
    let env: BTreeMap<&str, &str> = inspect
        .config
        .env
        .iter()
        .filter_map(|entry| entry.split_once('='))
        .collect();
    let first = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| env.get(name).filter(|value| !value.is_empty()))
            .map(|value| value.to_string())
    };
    // `--flag value` pairs of the command line, including one written inside `sh -c "…"`.
    let arguments: Vec<&str> = inspect
        .args
        .iter()
        .map(String::as_str)
        .chain(
            ["REDIS_ARGS", "VALKEY_EXTRA_FLAGS"]
                .iter()
                .filter_map(|name| env.get(name).copied()),
        )
        .flat_map(str::split_whitespace)
        .collect();
    let flag = |name: &str| {
        arguments
            .windows(2)
            .find(|pair| pair[0] == name)
            .map(|pair| pair[1])
            .or_else(|| {
                arguments
                    .iter()
                    .find_map(|argument| argument.strip_prefix(name)?.strip_prefix('='))
            })
            .map(|value| value.trim_matches(['"', '\'']))
            .map(|value| match value.strip_prefix('$') {
                Some(variable) => first(&[variable.trim_matches(['{', '}'])]).unwrap_or_default(),
                None => value.to_string(),
            })
            .filter(|value| !value.is_empty())
    };

    let mut port = port(engine);
    let (user, password, database) = match engine {
        DbEngine::Postgres => {
            port = first(&["PGPORT", "POSTGRESQL_PORT_NUMBER"])
                .and_then(|port| port.parse().ok())
                .unwrap_or(port);
            let user = first(&["POSTGRES_USER", "POSTGRESQL_USERNAME"]).unwrap_or_else(|| "postgres".into());
            let database = first(&["POSTGRES_DB", "POSTGRESQL_DATABASE"]).unwrap_or_else(|| user.clone());
            let password = first(&["POSTGRES_PASSWORD", "POSTGRESQL_PASSWORD"]);
            (Some(user), password, Some(database))
        }
        DbEngine::MySql | DbEngine::MariaDb => {
            let database = first(&["MARIADB_DATABASE", "MYSQL_DATABASE"]);
            let password = first(&["MARIADB_PASSWORD", "MYSQL_PASSWORD"]);
            match first(&["MARIADB_USER", "MYSQL_USER"]).filter(|_| password.is_some()) {
                Some(user) => (Some(user), password, database),
                None => (
                    Some(first(&["MARIADB_ROOT_USER", "MYSQL_ROOT_USER"]).unwrap_or_else(|| "root".into())),
                    first(&["MARIADB_ROOT_PASSWORD", "MYSQL_ROOT_PASSWORD"]),
                    database,
                ),
            }
        }
        DbEngine::MongoDb => {
            // `MONGO_` is the official image's, `MONGODB_INITDB_` MongoDB's own server images', the rest Bitnami's.
            let password = first(&[
                "MONGO_INITDB_ROOT_PASSWORD",
                "MONGODB_INITDB_ROOT_PASSWORD",
                "MONGODB_ROOT_PASSWORD",
            ]);
            let user = password.as_ref().map(|_| {
                first(&[
                    "MONGO_INITDB_ROOT_USERNAME",
                    "MONGODB_INITDB_ROOT_USERNAME",
                    "MONGODB_ROOT_USER",
                ])
                .unwrap_or_else(|| "root".into())
            });
            let database = first(&["MONGO_INITDB_DATABASE", "MONGODB_INITDB_DATABASE", "MONGODB_DATABASE"]);
            (user, password, database)
        }
        DbEngine::Redis => {
            port = flag("--port").and_then(|port| port.parse().ok()).unwrap_or(port);
            // Only some images read a variable themselves; sending it to an open server fails.
            let image = &inspect.config.image;
            let variables: &[&str] = if image.contains("bitnami") {
                &["REDIS_PASSWORD", "VALKEY_PASSWORD"]
            } else if image.contains("dragonfly") {
                &["DFLY_requirepass", "DFLY_PASSWORD"]
            } else {
                &[]
            };
            let password = flag("--requirepass").or_else(|| first(variables));
            (None, password, None)
        }
        DbEngine::LibSql => {
            let auth = first(&["SQLD_HTTP_AUTH"])
                .and_then(|auth| auth.strip_prefix("basic:").map(str::to_string))
                .and_then(|encoded| base64::engine::general_purpose::STANDARD.decode(encoded).ok())
                .and_then(|decoded| String::from_utf8(decoded).ok());
            match auth.as_deref().and_then(|auth| auth.split_once(':')) {
                Some((user, password)) => (Some(user.to_string()), Some(password.to_string()), None),
                None => (None, None, None),
            }
        }
    };

    DbTarget {
        engine,
        host: String::new(),
        port,
        database,
        user,
        password,
    }
}
