use app::jobs::deploy_service::{DeployPlan, plan_deploy};
use app::models::{Project, Service, ServiceKind, User};
use laravel::model::create;
use laravel::testing::prelude::*;

const PRELOAD: &str = "shared_preload_libraries=pg_stat_statements";

#[derive(Default)]
struct Setup<'a> {
    image: Option<&'a str>,
    start: Option<&'a str>,
    arguments: Option<&'a str>,
}

fn command(base: &Service, db_kind: &str, setup: Setup<'_>) -> Vec<String> {
    let mut service = base.clone();
    service.db_kind = Some(db_kind.to_string());
    service.image = setup.image.map(str::to_string);
    service.start_command = setup.start.map(str::to_string);
    service.command_args = setup.arguments.map(str::to_string);
    match plan_deploy(&service, "", 1) {
        Ok(DeployPlan::Database { container, .. }) => container.command,
        _ => panic!("{db_kind} should plan a database"),
    }
}

async fn database() -> laravel::Result<Service> {
    let user = create!(User {
        name: "Owner",
        email: "insights@example.com",
        password: "password123",
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "shop",
        slug: "shop",
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        name: "shop-db",
        kind: ServiceKind::Database,
        db_kind: Some("postgres"),
        port: 15432,
    })
    .await?;
    Service::find_or_fail(service.id).await
}

#[laravel::test]
async fn postgres_preloads_query_statistics_by_default(_app: Application) -> laravel::Result<()> {
    let service = database().await?;
    for image in [
        None,
        Some("postgres:17-alpine"),
        Some("docker.io/library/postgres:18"),
        Some("pgvector/pgvector:pg18"),
    ] {
        let setup = Setup {
            image,
            ..Setup::default()
        };
        assert_eq!(command(&service, "postgres", setup), ["-c", PRELOAD], "{image:?}");
    }
    let setup = Setup {
        arguments: Some("-c max_connections=200"),
        ..Setup::default()
    };
    assert_eq!(
        command(&service, "postgres", setup),
        ["-c", "max_connections=200", "-c", PRELOAD]
    );
    Ok(())
}

#[laravel::test]
async fn a_postgres_preload_list_of_the_users_own_is_left_alone(_app: Application) -> laravel::Result<()> {
    let service = database().await?;
    for arguments in [
        "-c shared_preload_libraries=auto_explain",
        "-cshared_preload_libraries=auto_explain",
        "--shared_preload_libraries=auto_explain",
        "--shared-preload-libraries=auto_explain",
        "-c config_file=/etc/postgresql/postgresql.conf",
    ] {
        let setup = Setup {
            arguments: Some(arguments),
            ..Setup::default()
        };
        let expected: Vec<_> = arguments.split(' ').collect();
        assert_eq!(command(&service, "postgres", setup), expected);
    }
    let setup = Setup {
        start: Some("postgres -c shared_preload_libraries=auto_explain"),
        ..Setup::default()
    };
    assert_eq!(
        command(&service, "postgres", setup),
        ["postgres", "-c", "shared_preload_libraries=auto_explain"]
    );
    Ok(())
}

#[laravel::test]
async fn images_and_commands_of_their_own_get_no_insight_flags(_app: Application) -> laravel::Result<()> {
    let service = database().await?;
    for (db_kind, image) in [
        ("postgres", "timescale/timescaledb:latest-pg17"),
        ("postgres", "supabase/postgres:15.8.1"),
        ("postgres", "bitnami/postgresql:17"),
        ("mongo", "bitnami/mongodb:8"),
    ] {
        let setup = Setup {
            image: Some(image),
            ..Setup::default()
        };
        assert!(command(&service, db_kind, setup).is_empty(), "{image}");
    }
    let setup = Setup {
        start: Some("/usr/local/bin/boot.sh"),
        ..Setup::default()
    };
    assert_eq!(command(&service, "postgres", setup), ["/usr/local/bin/boot.sh"]);
    Ok(())
}

#[laravel::test]
async fn mongo_profiles_slow_operations_by_default(_app: Application) -> laravel::Result<()> {
    let service = database().await?;
    assert_eq!(
        command(&service, "mongo", Setup::default()),
        ["--profile", "1", "--slowms", "100"]
    );
    Ok(())
}

#[laravel::test]
async fn mongo_profiling_settings_of_the_users_own_are_left_alone(_app: Application) -> laravel::Result<()> {
    let service = database().await?;
    for (arguments, expected) in [
        ("--profile 2 --slowms 5", vec!["--profile", "2", "--slowms", "5"]),
        ("--profile=0", vec!["--profile=0", "--slowms", "100"]),
        ("--slowms=250", vec!["--slowms=250", "--profile", "1"]),
    ] {
        let setup = Setup {
            arguments: Some(arguments),
            ..Setup::default()
        };
        assert_eq!(command(&service, "mongo", setup), expected);
    }
    Ok(())
}
