//! A failed, cancelled or repeated deployment must leave the host as it should: no stale image
//! passed off as new, no half-replaced stack, no key or config left behind or overwritten.

use std::collections::HashSet;

use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Deployment, DeploymentStatus, Project, Server, ServerTransport,
    Service, ServiceKind, ServiceStatus, SshKey, User,
};
use app::services::deploy::{ComposeState, compose_state, is_transient, ready_limit, remove_from_host, stack_build};
use app::services::log_files::{self, LogKind};
use app::services::server::executor::ServerExecutor;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::docker::ComposeContainer;
use os::exec::ExecError;

const RUNNING: &str = r#"{"Service":"web","Name":"web-1","State":"running","ExitCode":0}"#;

struct Fixture {
    server: Server,
    service: Service,
    user: User,
}

async fn fixture(tag: &str, kind: ServiceKind) -> laravel::Result<Fixture> {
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
        name: "release",
        slug: format!("release-{tag}"),
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "svc",
        kind: kind,
        image: Some("nginx:1.27"),
        port: 8080,
    })
    .await?;
    update!(service {
        source_type: Some(if kind == ServiceKind::Compose { "RAW" } else { "DOCKER" }),
        compose_yaml: Some("services:\n  web:\n    image: nginx:next\n"),
        status: ServiceStatus::Running,
        last_deployed_at: Some(laravel::now()),
    })
    .await?;

    Ok(Fixture { server, service, user })
}

async fn git_service(f: &mut Fixture, url: &str) -> laravel::Result<()> {
    let mut service = f.service.clone();
    update!(service {
        source_type: Some("GIT"),
        repo_url: Some(url),
        enable_submodules: true,
    })
    .await?;
    f.service = service;
    Ok(())
}

enum Reply {
    Ok(String),
    Fail(&'static str),
    /// Never answered, as a command that is still running when the deployment is stopped.
    Hang,
}

fn ok() -> Reply {
    Reply::Ok(String::new())
}

/// Stands in for the agent while `work` runs, and returns every command it was sent.
async fn answering<T>(
    server_id: u64,
    mut reply: impl FnMut(&str) -> Reply,
    work: impl Future<Output = T>,
) -> laravel::Result<(T, Vec<String>)> {
    let mut hanging = HashSet::new();
    let agent = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::server_id.eq(server_id))
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                if hanging.contains(&command.id) {
                    continue;
                }
                let (code, output) = match reply(&command.payload) {
                    Reply::Ok(output) => (0, output),
                    Reply::Fail(output) => (1, output.to_string()),
                    Reply::Hang => {
                        hanging.insert(command.id);
                        continue;
                    }
                };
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

async fn queue(f: &Fixture, rollback_of: Option<u64>) -> laravel::Result<Deployment> {
    create!(Deployment {
        service_id: f.service.id,
        status: DeploymentStatus::Queued,
        rollback_of_id: rollback_of,
    })
    .await
}

async fn run(
    f: &Fixture,
    deployment: u64,
    reply: impl FnMut(&str) -> Reply,
) -> laravel::Result<(Deployment, Vec<String>)> {
    let job = DeployService {
        deployment_id: deployment,
    };
    let (result, commands) = answering(f.server.id, reply, job.handle()).await?;
    result?;

    Ok((Deployment::find_or_fail(deployment).await?, commands))
}

async fn deploy(f: &Fixture, reply: impl FnMut(&str) -> Reply) -> laravel::Result<(Deployment, Vec<String>)> {
    let queued = queue(f, None).await?;
    run(f, queued.id, reply).await
}

fn position(commands: &[String], needles: &[&str]) -> Option<usize> {
    commands
        .iter()
        .position(|command| needles.iter().all(|needle| command.contains(needle)))
}

fn healthy(payload: &str) -> Reply {
    match payload.contains("State.Status") {
        true => Reply::Ok("running|0|healthy".into()),
        false => ok(),
    }
}

#[laravel::test]
async fn a_failed_pull_fails_the_deployment(_app: Application) -> laravel::Result<()> {
    let f = fixture("pull-fail", ServiceKind::App).await?;

    let (deployment, commands) = deploy(&f, |payload| match payload.contains(r#""image","pull""#) {
        true => Reply::Fail("manifest unknown"),
        false => healthy(payload),
    })
    .await?;

    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert!(deployment.logs().await.contains("docker pull failed"));
    assert_eq!(position(&commands, &[r#""container","run","--name""#]), None);
    Ok(())
}

#[laravel::test]
async fn an_interrupted_pull_is_retried(_app: Application) -> laravel::Result<()> {
    let f = fixture("pull-retry", ServiceKind::App).await?;
    let mut pulls = 0;

    let (deployment, commands) = deploy(&f, |payload| {
        if payload.contains(r#""image","pull""#) {
            pulls += 1;
            if pulls == 1 {
                return Reply::Fail("read tcp: connection reset by peer");
            }
        }
        healthy(payload)
    })
    .await?;

    assert_eq!(
        deployment.status,
        DeploymentStatus::Succeeded,
        "{}",
        deployment.logs().await
    );
    let sent = commands.iter().filter(|c| c.contains(r#""image","pull""#)).count();
    assert_eq!(sent, 2);
    Ok(())
}

#[laravel::test]
async fn the_compose_env_file_is_written_owner_only_and_renamed_into_place(_app: Application) -> laravel::Result<()> {
    let f = fixture("env-mode", ServiceKind::Compose).await?;

    let (_, commands) = deploy(&f, |_| ok()).await?;

    let env = format!("/opt/openoxide/compose/{}/.env", f.service.id);
    let staged = format!("{env}.");
    let created = position(&commands, &[r#""install","#, r#""0600""#, &staged]);
    let renamed = position(&commands, &[r#""mv""#, &staged, &format!("{env}\"")]);
    assert!(created.is_some() && created < renamed, "{commands:#?}");
    Ok(())
}

#[laravel::test]
async fn a_checkout_is_cloned_aside_and_then_swapped_in(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("staged-clone", ServiceKind::App).await?;
    git_service(&mut f, "https://git.example.com/acme/web.git").await?;
    let dir = format!("/opt/openoxide/apps/{}", f.service.id);
    let git_dir = format!("{dir}/.git");

    let (_, commands) = deploy(&f, |payload| {
        // The directory holds an uploaded archive: it exists but is no checkout.
        if payload.contains(r#""test""#) && payload.contains(&git_dir) {
            return Reply::Fail("");
        }
        healthy(payload)
    })
    .await?;

    let staging = format!("{dir}.clone");
    let cloned = position(&commands, &[r#""clone""#, &staging]);
    let cleared = position(&commands, &[r#""-rf""#, &format!("\"{dir}\"")]);
    let swapped = position(&commands, &[r#""mv""#, &staging, &format!("\"{dir}\"")]);
    let updated = position(&commands, &[r#""submodule","update""#]);
    assert!(cloned.is_some(), "{commands:#?}");
    assert!(
        cloned < cleared && cleared < swapped && swapped < updated,
        "{commands:#?}"
    );
    Ok(())
}

#[laravel::test]
async fn a_compose_rollback_updates_submodules_after_checking_out(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("submodules", ServiceKind::Compose).await?;
    git_service(&mut f, "https://git.example.com/acme/stack.git").await?;
    let mut source = queue(&f, None).await?;
    update!(source {
        status: DeploymentStatus::Succeeded,
        commit_sha: Some("abc123"),
    })
    .await?;
    let queued = queue(&f, Some(source.id)).await?;

    let (_, commands) = run(&f, queued.id, |_| ok()).await?;

    let checkout = position(&commands, &[r#""checkout""#, "abc123"]).expect("no checkout");
    assert!(
        position(&commands[checkout..], &[r#""submodule","update""#]).is_some(),
        "{commands:#?}"
    );
    Ok(())
}

#[laravel::test]
async fn the_deploy_key_is_removed_from_the_host(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("ssh-key", ServiceKind::App).await?;
    git_service(&mut f, "git@git.example.com:acme/web.git").await?;
    let key = create!(SshKey {
        user_id: f.user.id,
        name: "deploy",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "private",
        fingerprint: "SHA256:x",
    })
    .await?;
    let mut service = f.service.clone();
    update!(service {
        ssh_key_id: Some(key.id)
    })
    .await?;

    // Failing the fetch shows the key goes even when the deployment does not succeed.
    let (deployment, commands) = deploy(&f, |payload| match payload.contains(r#""fetch""#) {
        true => Reply::Fail("Permission denied (publickey)"),
        false => ok(),
    })
    .await?;

    assert_eq!(deployment.status, DeploymentStatus::Failed);
    let prefix = format!("/opt/openoxide/keys/git-key-{}-", key.id);
    let written = position(&commands, &[r#""dd""#, &prefix]);
    let removed = position(&commands, &[r#""rm""#, r#""-f""#, &prefix]);
    assert!(written.is_some() && written < removed, "{commands:#?}");
    Ok(())
}

/// Cancels the deployment at the first `compose up`, and reports `running` as what was up before.
async fn cancel_during_up(f: &Fixture, running: &'static str) -> laravel::Result<Vec<String>> {
    let queued = queue(f, None).await?;
    let job = DeployService {
        deployment_id: queued.id,
    };
    let mut ups = 0;
    let cancel_on_up = std::sync::Arc::new(tokio::sync::Notify::new());
    let seen = cancel_on_up.clone();
    let reply = move |payload: &str| {
        if payload.contains(r#""compose""#) && payload.contains(r#""up""#) {
            ups += 1;
            if ups == 1 {
                seen.notify_one();
                return Reply::Hang;
            }
        }
        if payload.contains(r#""compose""#) && payload.contains(r#""ps""#) {
            return Reply::Ok(running.into());
        }
        if payload.contains(r#""container","run","--rm""#) && payload.contains(r#""head""#) {
            return Reply::Ok("previous\n".into());
        }
        ok()
    };
    let work = async {
        let cancel = async {
            cancel_on_up.notified().await;
            let mut deployment = Deployment::find_or_fail(queued.id).await?;
            update!(deployment {
                status: DeploymentStatus::Cancelled,
            })
            .await?;
            laravel::Result::Ok(())
        };
        let (handled, cancelled): (laravel::Result<()>, laravel::Result<()>) = tokio::join!(job.handle(), cancel);
        cancelled?;
        handled
    };
    let (result, commands) = answering(f.server.id, reply, work).await?;
    result?;
    Ok(commands)
}

#[laravel::test]
async fn cancelling_a_compose_deploy_restores_the_previous_version(_app: Application) -> laravel::Result<()> {
    let f = fixture("cancel-restore", ServiceKind::Compose).await?;

    let commands = cancel_during_up(&f, RUNNING).await?;

    let ups = commands
        .iter()
        .filter(|command| command.contains(r#""compose""#) && command.contains(r#""up""#))
        .count();
    assert_eq!(ups, 2, "{commands:#?}");
    assert!(position(&commands, &[r#""compose""#, r#""down""#]).is_none());
    Ok(())
}

#[laravel::test]
async fn cancelling_a_first_compose_deploy_removes_what_it_started(_app: Application) -> laravel::Result<()> {
    let f = fixture("cancel-first", ServiceKind::Compose).await?;

    let commands = cancel_during_up(&f, "").await?;

    let down = position(&commands, &[r#""compose""#, r#""down""#]);
    assert!(down.is_some(), "{commands:#?}");
    assert!(!commands[down.unwrap()].contains("--volumes"));
    Ok(())
}

#[laravel::test]
async fn deleting_a_compose_service_removes_the_panels_override_files(_app: Application) -> laravel::Result<()> {
    let f = fixture("overrides", ServiceKind::Compose).await?;
    let executor = ServerExecutor::new(&f.server).map_err(laravel::Error::msg)?;

    let (result, commands) = answering(f.server.id, |_| ok(), remove_from_host(&f.service, &executor, false)).await?;
    result.map_err(laravel::Error::msg)?;

    for name in ["openoxide-build.yml", "openoxide-placement.yml"] {
        assert!(position(&commands, &[r#""rm""#, name]).is_some(), "{commands:#?}");
    }
    Ok(())
}

#[test]
fn only_passing_failures_are_retried() {
    let failed = |stderr: &str| ExecError::CommandFailed {
        code: Some(1),
        stderr: stderr.into(),
    };
    assert!(is_transient(&failed("net/http: TLS handshake timeout")));
    assert!(is_transient(&ExecError::ChannelOpen("closed".into())));
    assert!(!is_transient(&failed("unauthorized: authentication required")));
    assert!(!is_transient(&failed("manifest unknown")));
    assert!(!is_transient(&ExecError::Timeout { seconds: 180 }));
}

#[laravel::test]
async fn a_slow_healthcheck_is_waited_for(_app: Application) -> laravel::Result<()> {
    assert_eq!(ready_limit("").as_secs(), 180);
    // 60s start period, then four attempts of 300s + 10s.
    let slow = r#"{"Interval":300000000000,"Timeout":10000000000,"StartPeriod":60000000000,"Retries":3}"#;
    assert_eq!(ready_limit(slow).as_secs(), 1300);
    // Never past the deployment's own deadline.
    let endless = r#"{"Interval":86400000000000,"Retries":100}"#;
    assert_eq!(ready_limit(endless).as_secs(), 1800);
    Ok(())
}

#[test]
fn a_stack_whose_containers_all_exited_is_not_up() {
    let container = |state: &str| ComposeContainer {
        state: state.into(),
        ..Default::default()
    };
    assert_eq!(compose_state(&[container("exited")]), ComposeState::Finished);
    assert_eq!(
        compose_state(&[container("exited"), container("running")]),
        ComposeState::Up
    );
}

#[test]
fn services_whose_names_differ_only_in_punctuation_build_separate_images() -> Result<(), String> {
    let yaml = "services:\n  my_app:\n    build: ./a\n  my-app:\n    build: ./b\n  web:\n    build: ./c\n";
    let images = stack_build(yaml, "repo", 7)?.expect("builds").images;
    let image = |name: &str| images.iter().find(|(n, _)| n == name).map(|(_, i)| i.clone());

    assert_eq!(image("my-app").as_deref(), Some("repo-my-app:7"));
    assert_eq!(image("web").as_deref(), Some("repo-web:7"));
    assert!(image("my_app").is_some_and(|i| i.starts_with("repo-my-app-") && i.ends_with(":7")));
    Ok(())
}
