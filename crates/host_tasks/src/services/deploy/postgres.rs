//! What a Postgres image declares, and what a fresh database of it still needs.

use std::collections::BTreeMap;
use std::time::Duration;

use os::database::{PgIsReadyBuilder, PsqlBuilder};
use os::docker::DockerCli;

use crate::{DeployError, retry};

const PG_PARENT: &str = "/var/lib/postgresql";

const PG_DATA: &str = "/var/lib/postgresql/data";

const CREATE_EXTENSION: &str = "CREATE EXTENSION IF NOT EXISTS pg_stat_statements";

/// Over TCP, because the server that initialises an empty data directory listens on its socket only.
const HOST: &str = "127.0.0.1";

const READY_ATTEMPTS: u32 = 30;

const READY_POLL: Duration = Duration::from_secs(2);

/// The directory to persist for a Postgres image, from the `PGDATA` and `PG_MAJOR` it declares.
/// Fails rather than guessing, as a wrong mount leaves the database in a throwaway volume.
pub async fn postgres_data_path(docker: &DockerCli, image: &str) -> Result<String, String> {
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

pub async fn create_statements_extension(
    docker: &DockerCli,
    container: &str,
    env: &BTreeMap<String, String>,
) -> Result<(), String> {
    let user = env.get("POSTGRES_USER").map_or("postgres", String::as_str);
    let database = env.get("POSTGRES_DB").map_or(user, String::as_str);
    let containers = docker.containers();

    let ready = PgIsReadyBuilder::new().host(HOST).username(user).database(database);
    let mut attempt = 1;
    while let Err(error) = containers.exec(container).run(ready.argv()).await {
        if attempt == READY_ATTEMPTS {
            return Err(format!("the database did not accept connections: {error}"));
        }
        attempt += 1;
        tokio::time::sleep(READY_POLL).await;
    }

    // No password: the image trusts loopback, and one passed here would show in the process list.
    let psql = PsqlBuilder::new()
        .no_psqlrc()
        .host(HOST)
        .username(user)
        .database(database)
        .no_password()
        .command(CREATE_EXTENSION);
    containers
        .exec(container)
        .run(psql.argv())
        .await
        .map(drop)
        .map_err(|error| error.to_string())
}
