//! Recovery from containers attached to a deleted Docker network, answered by a fake agent.

#[path = "support/api_token.rs"]
mod api_token;

use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, AuditLog, Project, Server, Service, ServiceKind, User,
};
use app::services::deploy::is_stale_network_error;
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const STALE: &str = "failed to set up container networking: network \
    f1dfd4e77ca5e9dd159cc2e20e5301887567fa4ec838f5e8aea59bf6c9b9a861 not found";
const OOM: &str = "OCI runtime create failed: container init was OOM-killed";

#[test]
fn detects_a_container_attached_to_a_deleted_network() {
    assert!(is_stale_network_error(STALE));
    assert!(is_stale_network_error(&format!(
        "Error response from daemon: {STALE}\n"
    )));
    assert!(is_stale_network_error(
        "Error response from daemon: network f1dfd4e77ca5 not found"
    ));
    assert!(is_stale_network_error(
        "Could not attach to network f1df: rpc error: code = NotFound desc = network f1df not found"
    ));
}

#[test]
fn ignores_other_failures() {
    for message in [
        OOM,
        "pull access denied for missing/image",
        "Error response from daemon: No such image: redis:none",
        "Could not attach to network: permission denied",
        "failed to set up container networking: driver failed programming external connectivity",
        "Error response from daemon: network overlay not found",
        "network web declared as external, but could not be found",
    ] {
        assert!(!is_stale_network_error(message), "{message}");
    }
}

/// What the fake agent says to one `docker` command.
type Reply = (bool, String);

/// Answers every command until the request finishes, keeping each command's arguments.
async fn served(
    request: impl IntoFuture<Output = TestResponse>,
    reply: impl Fn(&[String], &[Vec<String>]) -> Reply,
) -> laravel::Result<(TestResponse, Vec<Vec<String>>)> {
    let mut ran: Vec<Vec<String>> = Vec::new();
    let answer = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let args = arguments(&serde_json::from_str(&command.payload)?);
                let (succeeded, output) = reply(&args, &ran);
                ran.push(args);
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &output).await?;
                update!(command {
                    status: if succeeded {
                        AgentCommandStatus::Succeeded
                    } else {
                        AgentCommandStatus::Failed
                    },
                    exit_code: Some(if succeeded { 0 } else { 1 }),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    let response = tokio::select! {
        response = request.into_future() => response,
        stopped = answer => panic!("the fake agent stopped: {stopped:?}"),
    };
    Ok((response, ran))
}

fn arguments(payload: &Value) -> Vec<String> {
    match payload {
        Value::Object(fields) => match fields.get("args") {
            Some(args) => serde_json::from_value(args.clone()).unwrap_or_default(),
            None => fields
                .values()
                .map(arguments)
                .find(|args| !args.is_empty())
                .unwrap_or_default(),
        },
        _ => Vec::new(),
    }
}

fn has(args: &[String], word: &str) -> bool {
    args.iter().any(|arg| arg == word)
}

/// The compose subcommands sent, in order.
fn compose_ran(ran: &[Vec<String>]) -> Vec<&str> {
    ran.iter()
        .filter(|args| has(args, "compose"))
        .filter_map(|args| {
            args.iter()
                .map(String::as_str)
                .find(|arg| ["start", "restart", "up", "down", "rm"].contains(arg))
        })
        .collect()
}

/// A project of one stopped container whose last start failed with `error`.
fn stopped_with(error: &'static str) -> impl Fn(&[String], &[Vec<String>]) -> Reply {
    move |args, _| {
        if has(args, "ps") {
            (true, "abc123\n".to_string())
        } else if has(args, "inspect") {
            let state = json!([{ "State": { "Status": "exited", "Running": false, "Error": error } }]);
            (true, state.to_string())
        } else {
            (true, String::new())
        }
    }
}

/// Docker refuses the first `subcommand` with `error`; nothing is left to inspect.
fn refusing(subcommand: &'static str, error: &'static str) -> impl Fn(&[String], &[Vec<String>]) -> Reply {
    move |args, ran| {
        if has(args, subcommand) && !ran.iter().any(|earlier| has(earlier, subcommand)) {
            (false, error.to_string())
        } else {
            (true, String::new())
        }
    }
}

async fn compose_service() -> laravel::Result<(User, Service)> {
    let owner = User::factory().create().await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "10.0.0.14",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "shop",
        slug: "shop",
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        name: "stack",
        kind: ServiceKind::Compose,
        port: 80,
    })
    .await?;
    update!(service {
        server_id: Some(server.id),
    })
    .await?;
    Ok((owner, service))
}

async fn audit_note(action: &str) -> laravel::Result<String> {
    let log = AuditLog::query()
        .filter(AuditLog::action.eq(action))
        .first()
        .await?
        .expect("an audit entry");
    Ok(log.metadata.unwrap_or_default())
}

#[laravel::test]
async fn a_stale_container_is_recreated_instead_of_started(app: Application) -> laravel::Result<()> {
    let (owner, service) = compose_service().await?;

    let request = app
        .post(format!("/api/v1/services/{}/start", service.id))
        .header("authorization", api_token::bearer(&owner).await?);
    let (response, ran) = served(request, stopped_with(STALE)).await?;

    response.assert_successful();
    assert_eq!(compose_ran(&ran), ["up"]);
    let up = ran.iter().find(|args| has(args, "up")).expect("compose up");
    assert!(has(up, "--detach"));
    assert!(!has(up, "--volumes") && !has(up, "--renew-anon-volumes"));
    assert!(audit_note("service.started").await?.contains("deleted Docker network"));
    Ok(())
}

#[laravel::test]
async fn a_restart_refused_for_a_missing_network_recreates_then_restarts(app: Application) -> laravel::Result<()> {
    let (owner, service) = compose_service().await?;

    let request = app.post(format!("/services/{}/restart", service.id)).acting_as(&owner);
    let (response, ran) = served(request, refusing("restart", STALE)).await?;

    response.assert_redirect();
    assert_eq!(compose_ran(&ran), ["restart", "up", "restart"]);
    assert!(
        audit_note("service.restarted")
            .await?
            .contains("deleted Docker network")
    );
    Ok(())
}

#[laravel::test]
async fn another_start_failure_is_reported_without_recreating(app: Application) -> laravel::Result<()> {
    let (owner, service) = compose_service().await?;

    let request = app
        .post(format!("/api/v1/services/{}/start", service.id))
        .header("authorization", api_token::bearer(&owner).await?);
    let (response, ran) = served(request, refusing("start", OOM)).await?;

    assert!(response.json().to_string().contains("OOM-killed"));
    assert_eq!(compose_ran(&ran), ["start"]);
    Ok(())
}

#[laravel::test]
async fn a_recreation_that_fails_says_so(app: Application) -> laravel::Result<()> {
    let (owner, service) = compose_service().await?;

    let request = app
        .post(format!("/api/v1/services/{}/start", service.id))
        .header("authorization", api_token::bearer(&owner).await?);
    let (response, ran) = served(request, |args, _| {
        if has(args, "start") {
            (false, STALE.to_string())
        } else if has(args, "up") {
            (false, "no space left on device".to_string())
        } else {
            (true, String::new())
        }
    })
    .await?;

    let body = response.json().to_string();
    assert!(
        body.contains("recreating them") && body.contains("no space left"),
        "{body}"
    );
    assert_eq!(compose_ran(&ran), ["start", "up"]);
    Ok(())
}
