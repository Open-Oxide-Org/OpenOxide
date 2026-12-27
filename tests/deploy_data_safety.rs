//! Deleting, redeploying and rolling back a service must not lose or corrupt its data.

use std::future::Future;

use app::actions::backups::logical_dump;
use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Deployment, DeploymentStatus, Project, Server, ServerTransport,
    Service, ServiceKind, ServiceStatus, User,
};
use app::services::deploy::remove_from_host;
use app::services::log_files::{self, LogKind};
use app::services::server::executor::ServerExecutor;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

const COMPOSE: &str = "services:\n  web:\n    image: nginx:next\n";

struct Fixture {
    server: Server,
    service: Service,
}

async fn fixture(tag: &str, kind: ServiceKind, image: &str) -> laravel::Result<Fixture> {
    let user = create!(User {
        name: "Owner",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "data",
        slug: format!("data-{tag}"),
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "svc",
        kind: kind,
        image: Some(image),
        port: 8080,
    })
    .await?;
    update!(service {
        db_kind: (kind == ServiceKind::Database).then_some("postgres"),
        source_type: Some(if kind == ServiceKind::Compose { "RAW" } else { "DOCKER" }),
        compose_yaml: Some(COMPOSE),
        status: ServiceStatus::Running,
        last_deployed_at: Some(laravel::now()),
    })
    .await?;

    Ok(Fixture { server, service })
}

/// Runs `work` while standing in for the agent, and returns every command it was sent.
async fn answering<T>(
    server_id: u64,
    mut reply: impl FnMut(&str) -> (i32, String),
    work: impl Future<Output = T>,
) -> laravel::Result<(T, Vec<String>)> {
    let agent = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::server_id.eq(server_id))
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let (code, output) = reply(&command.payload);
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &output).await?;
                update!(command {
                    status: if code == 0 {
                        AgentCommandStatus::Succeeded
                    } else {
                        AgentCommandStatus::Failed
                    },
                    exit_code: Some(code),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        laravel::Result::Ok(())
    };
    let done = tokio::select! {
        done = work => done,
        stopped = agent => return Err(stopped.expect_err("the agent loop only ends on an error")),
    };
    let commands = AgentCommand::query()
        .filter(AgentCommand::server_id.eq(server_id))
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| command.payload.into_inner())
        .collect();

    Ok((done, commands))
}

async fn deploy(f: &Fixture, reply: impl FnMut(&str) -> (i32, String)) -> laravel::Result<(Deployment, Vec<String>)> {
    let queued = create!(Deployment {
        service_id: f.service.id,
        status: DeploymentStatus::Queued,
    })
    .await?;
    let job = DeployService {
        deployment_id: queued.id,
    };
    let (result, commands) = answering(f.server.id, reply, job.handle()).await?;
    result?;

    Ok((Deployment::find_or_fail(queued.id).await?, commands))
}

fn used(commands: &[String], needle: &str) -> bool {
    commands.iter().any(|command| command.contains(needle))
}

#[laravel::test]
async fn deleting_a_compose_service_but_keeping_data_leaves_its_checkout(_app: Application) -> laravel::Result<()> {
    let f = fixture("keep-repo", ServiceKind::Compose, "nginx").await?;
    let executor = ServerExecutor::new(&f.server).map_err(laravel::Error::msg)?;

    let (warnings, commands) = answering(
        f.server.id,
        |_| (0, String::new()),
        remove_from_host(&f.service, &executor, false),
    )
    .await?;

    let warnings = warnings.map_err(laravel::Error::msg)?;
    let removed_repo = commands
        .iter()
        .any(|command| command.contains(r#""-rf""#) && command.contains("/repo\""));
    assert!(!removed_repo, "{commands:#?}");
    assert!(warnings.iter().any(|warning| warning.contains("/repo")), "{warnings:?}");
    Ok(())
}

/// A host whose container is up, listing `-previous` and `-retired` only when told they exist.
fn image_host(payload: &str, name: &str, leftover: Option<&str>) -> (i32, String) {
    if payload.contains(r#""container","ls""#) {
        let listed = [
            Some(name.to_string()),
            leftover.map(|suffix| format!("{name}-{suffix}")),
        ]
        .into_iter()
        .flatten()
        .find(|container| payload.contains(&format!("name=^/{container}$")));
        return (0, listed.unwrap_or_default());
    }
    if payload.contains("State.Status") {
        return (0, "running|0|healthy".into());
    }
    (0, String::new())
}

#[laravel::test]
async fn a_replaced_container_is_retired_before_it_is_deleted(_app: Application) -> laravel::Result<()> {
    let f = fixture("retire", ServiceKind::App, "nginx:1.27").await?;
    let name = format!("openoxide-svc-{}", f.service.id);

    let (deployment, commands) = deploy(&f, |payload| image_host(payload, &name, None)).await?;

    assert_eq!(
        deployment.status,
        DeploymentStatus::Succeeded,
        "{}",
        deployment.logs().await
    );
    let retire = format!(r#""rename","{name}-previous","{name}-retired""#);
    let renamed = commands.iter().position(|command| command.contains(&retire));
    let renamed = renamed.unwrap_or_else(|| panic!("never retired: {commands:#?}"));
    assert!(
        commands[renamed..]
            .iter()
            .any(|command| command.contains(r#""rm""#) && command.contains(&format!("{name}-retired"))),
        "{commands:#?}"
    );
    Ok(())
}

#[laravel::test]
async fn a_retired_leftover_is_deleted_and_never_restored(_app: Application) -> laravel::Result<()> {
    let f = fixture("leftover", ServiceKind::App, "nginx:1.27").await?;
    let name = format!("openoxide-svc-{}", f.service.id);

    let (deployment, commands) = deploy(&f, |payload| image_host(payload, &name, Some("retired"))).await?;

    assert_eq!(
        deployment.status,
        DeploymentStatus::Succeeded,
        "{}",
        deployment.logs().await
    );
    let first_rename = commands.iter().position(|command| command.contains(r#""rename""#));
    let dropped = commands
        .iter()
        .position(|command| command.contains(r#""rm""#) && command.contains(&format!("{name}-retired")));
    assert!(dropped.expect("the leftover is removed") < first_rename.expect("the live one is set aside"));
    assert!(
        !used(&commands, &format!(r#""rename","{name}-retired""#)),
        "{commands:#?}"
    );
    Ok(())
}

fn database_host(payload: &str, image_env: &str) -> (i32, String) {
    if payload.contains(r#""image","inspect""#) {
        return (0, format!(r#"[{{"Id":"sha256:1","Config":{{"Env":{image_env}}}}}]"#));
    }
    if payload.contains("State.Status") {
        return (0, "running|0|healthy".into());
    }
    (0, String::new())
}

const DIGEST: &str = "postgres@sha256:9f8e1111111111111111111111111111111111111111111111111111111111aa";

#[laravel::test]
async fn postgres_data_is_mounted_where_the_image_keeps_it(_app: Application) -> laravel::Result<()> {
    for (tag, image, env, target) in [
        (
            "pg17",
            DIGEST,
            r#"["PG_MAJOR=17","PGDATA=/var/lib/postgresql/data"]"#,
            "/var/lib/postgresql/data",
        ),
        (
            "pg18",
            "pgvector/pgvector:0.8.0-pg18",
            r#"["PG_MAJOR=18","PGDATA=/var/lib/postgresql/18/docker"]"#,
            "/var/lib/postgresql",
        ),
        (
            "major-only",
            "org/pg:2024.1",
            r#"["PG_MAJOR=16"]"#,
            "/var/lib/postgresql/data",
        ),
    ] {
        let f = fixture(tag, ServiceKind::Database, image).await?;

        let (deployment, commands) = deploy(&f, |payload| database_host(payload, env)).await?;

        assert_eq!(
            deployment.status,
            DeploymentStatus::Succeeded,
            "{}",
            deployment.logs().await
        );
        let mount = format!("/opt/openoxide/db/{}/data:{target}\"", f.service.id);
        let mount_flag = format!("source=/opt/openoxide/db/{}/data,target={target}\"", f.service.id);
        assert!(
            used(&commands, &mount) || used(&commands, &mount_flag),
            "{image}: {commands:#?}"
        );
    }
    Ok(())
}

#[laravel::test]
async fn a_postgres_image_that_names_no_data_directory_is_not_started(_app: Application) -> laravel::Result<()> {
    let f = fixture("pg-unknown", ServiceKind::Database, "org/pg:17").await?;

    let (deployment, commands) = deploy(&f, |payload| database_host(payload, r#"["PATH=/bin"]"#)).await?;

    assert_eq!(
        deployment.status,
        DeploymentStatus::Failed,
        "{}",
        deployment.logs().await
    );
    assert!(
        deployment.logs().await.contains("PG_MAJOR"),
        "{}",
        deployment.logs().await
    );
    assert!(!used(&commands, r#""run""#), "{commands:#?}");
    Ok(())
}

#[laravel::test]
async fn a_dump_is_staged_where_the_running_container_has_its_data(_app: Application) -> laravel::Result<()> {
    let f = fixture("dump", ServiceKind::Database, DIGEST).await?;
    let executor = ServerExecutor::new(&f.server).map_err(laravel::Error::msg)?;
    let backup = create!(app::models::ServiceBackup {
        service_id: f.service.id,
        name: "nightly",
        volume_name: format!("/opt/openoxide/db/{}/data", f.service.id),
        database_name: Some("shop"),
    })
    .await?;
    let dump = logical_dump(&f.service, &backup, &backup.volume_name)
        .expect("a database directory is dumped")
        .map_err(laravel::Error::msg)?;
    let data = format!("/opt/openoxide/db/{}/data", f.service.id);

    let (mounted, _) = answering(
        f.server.id,
        |payload| {
            if payload.contains(r#""container","ls""#) {
                return (0, r#"{"ID":"abc","Names":"db","State":"running"}"#.into());
            }
            if payload.contains(r#""container","inspect""#) {
                let mounts = format!(r#"[{{"Id":"abc","Mounts":[{{"Source":"{data}","Destination":"/srv/pg"}}]}}]"#);
                return (0, mounts);
            }
            (0, String::new())
        },
        async {
            let commands = executor.command_executor().await?;
            Ok::<_, String>(dump.located_scratch(&commands).await)
        },
    )
    .await?;

    let scratch = mounted.map_err(laravel::Error::msg)?.expect("staging is possible");
    assert_eq!(scratch.container_dir, "/srv/pg");
    Ok(())
}

#[laravel::test]
async fn a_file_too_large_to_read_whole_is_never_written_back(_app: Application) -> laravel::Result<()> {
    let f = fixture("truncated", ServiceKind::Compose, "nginx").await?;
    let huge = "#".repeat(256 * 1024 + 1);
    let mut ups = 0;

    let (deployment, commands) = deploy(&f, |payload| {
        if payload.contains(r#""up","#) {
            ups += 1;
        }
        if payload.contains(r#""compose""#) && payload.contains(r#""ps""#) && payload.contains("json") {
            let (state, exit) = if ups == 1 { ("exited", 1) } else { ("running", 0) };
            let row = format!(r#"{{"Service":"web","Name":"1-web-1","State":"{state}","ExitCode":{exit}}}"#);
            return (0, row);
        }
        if payload.contains("traefik:v3") && payload.contains("docker-compose.yml") {
            return (0, huge.clone());
        }
        (0, String::new())
    })
    .await?;

    assert_eq!(
        deployment.status,
        DeploymentStatus::Failed,
        "{}",
        deployment.logs().await
    );
    assert!(!used(&commands, "################"), "the cut file was written back");
    assert!(
        deployment.logs().await.contains("larger than 256 KiB"),
        "{}",
        deployment.logs().await
    );
    Ok(())
}

#[laravel::test]
async fn a_stack_that_cannot_be_listed_is_not_taken_for_gone(_app: Application) -> laravel::Result<()> {
    let f = fixture("unlisted", ServiceKind::Compose, "nginx").await?;
    let executor = ServerExecutor::new(&f.server).map_err(laravel::Error::msg)?;

    for (answer, removed) in [
        ("Error response from daemon: permission denied", false),
        ("Error response from daemon: This node is not a swarm manager.", true),
    ] {
        let (result, commands) = answering(
            f.server.id,
            |payload| match payload.contains(r#""stack","services""#) {
                true => (1, answer.into()),
                false => (0, String::new()),
            },
            remove_from_host(&f.service, &executor, false),
        )
        .await?;

        assert_eq!(result.is_ok(), removed, "{answer}: {result:?} {commands:#?}");
    }
    Ok(())
}

#[laravel::test]
async fn a_stack_whose_tasks_stay_is_not_reported_removed(_app: Application) -> laravel::Result<()> {
    let f = fixture("lingering", ServiceKind::Compose, "nginx").await?;
    let executor = ServerExecutor::new(&f.server).map_err(laravel::Error::msg)?;
    let task = format!("{}_web", f.service.id);

    let (result, _) = answering(
        f.server.id,
        |payload| {
            if payload.contains(r#""stack","services""#) {
                return (0, task.clone());
            }
            if payload.contains(r#""container","ls""#) {
                return (0, format!("{task}.1.x"));
            }
            (0, String::new())
        },
        remove_from_host(&f.service, &executor, false),
    )
    .await?;

    let error = result.expect_err("tasks are still there");
    assert!(error.contains("still running"), "{error}");
    Ok(())
}
