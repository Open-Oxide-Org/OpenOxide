//! Which databases the studio offers a compose stack or an application, and how it signs in to them.

use app::models::{Project, Server, Service, ServiceKind, ServiceStatus, User};
use app::services::studio::targets::{compose_targets, container_target, image_engine};
use host_runner::db_studio::DbEngine;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::docker::ContainerInspect;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn inspect(image: &str, env: &[&str], args: &[&str]) -> ContainerInspect {
    serde_json::from_value(json!({ "Args": args, "Config": { "Image": image, "Env": env } })).unwrap()
}

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Studio",
        email: email,
        password: "password123",
    })
    .await
}

async fn project(owner: &User, slug: &str) -> laravel::Result<(Project, Server)> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: "node",
        host: "10.0.0.7",
    })
    .await?;
    update!(server { is_local: Some(true) }).await?;
    let project = create!(Project {
        user_id: owner.id,
        name: slug,
        slug: slug,
        description: None::<String>,
    })
    .await?;
    Ok((project, server))
}

/// A running libSQL database service published on `port` of the panel's own host.
async fn database(project: &Project, server: &Server, port: u16) -> laravel::Result<Service> {
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "store",
        kind: ServiceKind::Database,
        db_kind: Some("libsql"),
        db_password_encrypted: Some("s3cret-db-password"),
        port: i32::from(port),
    })
    .await?;
    update!(service {
        status: ServiceStatus::Running,
        external_port: Some(i32::from(port)),
    })
    .await?;
    Ok(service)
}

async fn application(project: &Project, server: &Server, env: &str) -> laravel::Result<Service> {
    create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: ServiceKind::App,
        env_vars_encrypted: Some(env),
    })
    .await
}

#[test]
fn only_database_images_are_recognised() {
    assert_eq!(image_engine("postgis/postgis:16-3.4"), Some(DbEngine::Postgres));
    assert_eq!(image_engine("registry:5000/library/redis"), Some(DbEngine::Redis));
    assert_eq!(image_engine("valkey/valkey:8@sha256:abc"), Some(DbEngine::Redis));
    assert_eq!(image_engine("mongo:8"), Some(DbEngine::MongoDb));
    assert_eq!(image_engine("mongo-express"), None);
    assert_eq!(image_engine("rediscommander/redis-commander"), None);
    assert_eq!(image_engine("prom/postgres-exporter"), None);
}

fn assert_engine(engine: DbEngine, images: &[&str]) {
    for image in images {
        assert_eq!(image_engine(image), Some(engine), "{image}");
    }
}

#[test]
fn postgres_compatible_images_are_recognised() {
    assert_engine(
        DbEngine::Postgres,
        &[
            "postgres",
            "postgresql:17",
            "postgis/postgis:16-3.4",
            "timescale/timescaledb:latest-pg16",
            "timescale/timescaledb-ha:pg17",
            "pgvector/pgvector:pg17",
            "ankane/pgvector",
            "paradedb/paradedb:latest",
            "citusdata/citus:13",
            "supabase/postgres:15.8.1",
            "tensorchord/pgvecto-rs:pg16-v0.3.0",
            "ghcr.io/tensorchord/vchord-postgres:pg17",
            "groonga/pgroonga",
            "ghcr.io/cloudnative-pg/postgresql:17",
            "bitnami/postgresql:17",
            "bitnamilegacy/postgresql-repmgr:16",
            "pgautoupgrade/pgautoupgrade:17-alpine",
        ],
    );
}

#[test]
fn mysql_and_mariadb_compatible_images_are_recognised() {
    assert_engine(
        DbEngine::MySql,
        &[
            "mysql:8.4",
            "mysql/mysql-server:8.0",
            "container-registry.oracle.com/mysql/community-server:8.4",
            "percona:8",
            "percona/percona-server:8.4",
            "percona/percona-xtradb-cluster:8.0",
            "bitnami/mysql",
            "bitnamilegacy/mysql:8.4",
            "oracle/mysql-server",
            "lscr.io/linuxserver/mysql",
        ],
    );
    assert_engine(
        DbEngine::MariaDb,
        &[
            "mariadb:11",
            "quay.io/mariadb/server:11",
            "bitnami/mariadb",
            "bitnamilegacy/mariadb-galera:11",
            "lscr.io/linuxserver/mariadb:latest",
        ],
    );
}

#[test]
fn document_key_value_and_libsql_images_are_recognised() {
    assert_engine(
        DbEngine::MongoDb,
        &[
            "mongo:8",
            "mongodb/mongodb-community-server:8.0",
            "mongodb/mongodb-enterprise-server",
            "bitnami/mongodb",
            "bitnamilegacy/mongodb:8",
            "percona/percona-server-mongodb:8.0",
        ],
    );
    assert_engine(
        DbEngine::Redis,
        &[
            "redis:8-alpine",
            "redis/redis-stack:latest",
            "redis/redis-stack-server",
            "redislabs/redismod",
            "valkey/valkey:8",
            "eqalpha/keydb",
            "docker.dragonflydb.io/dragonflydb/dragonfly:v1.25",
            "bitnami/redis",
            "bitnamilegacy/redis:7",
            "bitnami/valkey",
        ],
    );
    assert_engine(
        DbEngine::LibSql,
        &[
            "tursodatabase/libsql-server",
            "ghcr.io/tursodatabase/libsql-server:v0.24.32",
            "sqld",
        ],
    );
}

#[test]
fn custom_registries_tags_and_digests_do_not_hide_a_database() {
    assert_engine(
        DbEngine::Postgres,
        &[
            "registry.local:5000/mirror/timescale/timescaledb:pg16@sha256:abc",
            "harbor.example.com/proxy/citusdata/citus@sha256:abc",
            "GHCR.io/ParadeDB/ParadeDB:v1",
        ],
    );
    assert_engine(DbEngine::MariaDb, &["registry:5000/mariadb/server:11"]);
}

#[test]
fn tools_beside_a_database_are_not_databases() {
    for image in [
        "dpage/pgadmin4",
        "pgadmin",
        "bitnami/pgbouncer",
        "edoburu/pgbouncer",
        "prometheuscommunity/postgres-exporter",
        "rediscommander/redis-commander",
        "redis-commander",
        "redis/redisinsight",
        "oliver006/redis_exporter",
        "mongo-express",
        "phpmyadmin",
        "phpmyadmin/phpmyadmin",
        "adminer",
        "prodrigestivill/postgres-backup-local",
        "postgres-backup",
        "acme/my-app-postgres-worker",
        "postgrest/postgrest",
        "bitnami/mysqld-exporter",
        "linuxserver/mysql-workbench",
        "percona/pmm-server",
        "bitnami/redis-sentinel",
        "acme/server",
        "dragonflyoss/dragonfly",
        "acme/citus",
        "pingcap/tidb",
        "cockroachdb/cockroach",
        "yugabytedb/yugabyte",
    ] {
        assert_eq!(image_engine(image), None, "{image}");
    }
}

#[test]
fn bitnami_and_vendor_variables_sign_in() {
    let sign_in = |engine, image: &str, env: &[&str], args: &[&str]| {
        let target = container_target(engine, &inspect(image, env, args));
        (target.user, target.password, target.database, target.port)
    };
    let expected = |user: Option<&str>, password: &str, database: Option<&str>, port: u16| {
        let owned = |value: &str| value.to_string();
        (user.map(owned), Some(owned(password)), database.map(owned), port)
    };

    assert_eq!(
        sign_in(
            DbEngine::Postgres,
            "bitnami/postgresql",
            &[
                "POSTGRESQL_USERNAME=app",
                "POSTGRESQL_PASSWORD=pw",
                "POSTGRESQL_DATABASE=shop",
                "POSTGRESQL_PORT_NUMBER=6000",
            ],
            &[],
        ),
        expected(Some("app"), "pw", Some("shop"), 6000)
    );
    assert_eq!(
        sign_in(
            DbEngine::MySql,
            "bitnami/mysql",
            &["MYSQL_ROOT_USER=admin", "MYSQL_ROOT_PASSWORD=pw"],
            &[],
        ),
        expected(Some("admin"), "pw", None, 3306)
    );
    assert_eq!(
        sign_in(DbEngine::MariaDb, "bitnami/mariadb", &["MARIADB_ROOT_PASSWORD=pw"], &[]),
        expected(Some("root"), "pw", None, 3306)
    );
    assert_eq!(
        sign_in(
            DbEngine::MongoDb,
            "bitnami/mongodb",
            &["MONGODB_ROOT_USER=admin", "MONGODB_ROOT_PASSWORD=pw"],
            &[],
        ),
        expected(Some("admin"), "pw", None, 27017)
    );
    assert_eq!(
        sign_in(
            DbEngine::MongoDb,
            "mongodb/mongodb-community-server",
            &["MONGODB_INITDB_ROOT_USERNAME=admin", "MONGODB_INITDB_ROOT_PASSWORD=pw"],
            &[],
        ),
        expected(Some("admin"), "pw", None, 27017)
    );
    for (image, variable) in [
        ("bitnamilegacy/redis", "REDIS_PASSWORD=pw"),
        ("bitnami/valkey", "VALKEY_PASSWORD=pw"),
        ("dragonflydb/dragonfly", "DFLY_requirepass=pw"),
    ] {
        assert_eq!(
            sign_in(DbEngine::Redis, image, &[variable], &[]),
            expected(None, "pw", None, 6379),
            "{image}"
        );
    }
    assert_eq!(
        sign_in(
            DbEngine::Redis,
            "dragonflydb/dragonfly",
            &[],
            &["--requirepass=pw", "--port=6380"],
        ),
        expected(None, "pw", None, 6380)
    );
    assert_eq!(
        sign_in(
            DbEngine::Redis,
            "valkey/valkey",
            &["VALKEY_EXTRA_FLAGS=--requirepass pw"],
            &[],
        ),
        expected(None, "pw", None, 6379)
    );
}

#[test]
fn a_compose_file_lists_its_databases_in_order() {
    let yaml = "services:\n  app:\n    image: nginx\n  db:\n    image: ${DB_IMAGE:-postgres:16}\n  \
                cache:\n    image: redis:${TAG}\n  built:\n    build: .\n";
    let targets = compose_targets(yaml, "TAG=7");
    let found: Vec<_> = targets
        .iter()
        .map(|target| (target.key.as_str(), target.engine, target.image.as_deref().unwrap()))
        .collect();
    assert_eq!(
        found,
        [
            ("db", DbEngine::Postgres, "postgres:16"),
            ("cache", DbEngine::Redis, "redis:7"),
        ]
    );
    assert!(compose_targets("services:\n  web:\n    image: nginx\n", "").is_empty());
    assert!(compose_targets("not: [valid", "").is_empty());
}

#[test]
fn a_container_is_signed_in_to_with_what_it_was_started_with() {
    let postgres = container_target(
        DbEngine::Postgres,
        &inspect("postgres:14", &["POSTGRES_USER=ap", "POSTGRES_PASSWORD=pw"], &[]),
    );
    assert_eq!(
        (postgres.user.as_deref(), postgres.password.as_deref()),
        (Some("ap"), Some("pw"))
    );
    assert_eq!((postgres.database.as_deref(), postgres.port), (Some("ap"), 5432));

    let protected = container_target(
        DbEngine::Redis,
        &inspect(
            "redis:7",
            &["SECRET=pw"],
            &["redis-server", "--requirepass", "${SECRET}", "--port", "6380"],
        ),
    );
    assert_eq!((protected.password.as_deref(), protected.port), (Some("pw"), 6380));
    // The official image ignores the variable, so sending it to an open server would be refused.
    let open = container_target(DbEngine::Redis, &inspect("redis:7", &["REDIS_PASSWORD=pw"], &[]));
    assert_eq!(open.password, None);

    let mysql = container_target(DbEngine::MySql, &inspect("mysql:8", &["MYSQL_ROOT_PASSWORD=pw"], &[]));
    assert_eq!(
        (mysql.user.as_deref(), mysql.password.as_deref()),
        (Some("root"), Some("pw"))
    );
}

#[laravel::test]
async fn an_application_opens_only_the_database_its_variables_point_at(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let sqld = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/pipeline"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [{
            "type": "ok",
            "response": { "type": "execute", "result": { "cols": [], "rows": [], "affected_row_count": 0 } },
        }] })))
        .mount(&sqld)
        .await;
    let (project_, server) = project(&owner, "data").await?;
    let store = database(&project_, &server, sqld.address().port()).await?;
    let web = application(
        &project_,
        &server,
        &format!("DATABASE_URL=libsql://openoxide-svc-{}:8080", store.id),
    )
    .await?;

    app.get(format!("/services/{}", web.id))
        .acting_as(&owner)
        .await
        .assert_inertia()
        .component("ServiceShow")
        .equals("studioTargets.0.database_service_id", store.id)
        .equals("studioTargets.0.engine", "libsql");
    app.get(format!("/services/{}/studio/schema", web.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("engine", "libsql");
    app.get(format!("/services/{}/studio/schema?target=999999", web.id))
        .acting_as(&owner)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);

    let outsider = user("outsider@example.com").await?;
    app.get(format!("/services/{}/studio/schema", web.id))
        .acting_as(&outsider)
        .await
        .assert_status(StatusCode::FORBIDDEN);
    Ok(())
}

#[laravel::test]
async fn an_address_outside_the_project_is_never_dialled(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let other = user("other@example.com").await?;
    let (theirs, their_server) = project(&other, "theirs").await?;
    let foreign = database(&theirs, &their_server, 8080).await?;
    let (mine, server) = project(&owner, "mine").await?;
    let web = application(
        &mine,
        &server,
        &format!(
            "DATABASE_URL=libsql://openoxide-svc-{}:8080\nREDIS_URL=redis://169.254.169.254:6379",
            foreign.id
        ),
    )
    .await?;

    app.get(format!("/services/{}", web.id))
        .acting_as(&owner)
        .await
        .assert_inertia()
        .equals("studioTargets", Value::Array(Vec::new()));
    app.post(format!("/services/{}/studio/query", web.id))
        .acting_as(&owner)
        .json(json!({ "query": "SELECT 1", "target": foreign.id.to_string() }))
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    Ok(())
}
