//! A cancelled Swarm deployment removes the stack only of a service Docker said did not exist.

use std::cell::Cell;
use std::time::Duration;

use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Deployment, DeploymentStatus, Project, Server,
    ServerTransport, Service, ServiceKind, User,
};
use app::services::deploy::swarm::rollout::wait_replicas;
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

async fn fixture(tag: &str) -> laravel::Result<(Server, Deployment)> {
    let user = create!(User {
        name: "Swarmer",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "manager-1",
        host: "10.0.0.9",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_node_id: Some("node1"),
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "swarm-project",
        slug: format!("swarm-{tag}"),
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: ServiceKind::App,
        image: Some("nginx:1.27"),
        port: 8080,
    })
    .await?;
    update!(service {
        source_type: Some("DOCKER"),
        deploy_mode: DeployMode::Swarm,
    })
    .await?;
    let deployment = create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Queued,
    })
    .await?;

    Ok((server, deployment))
}

/// A manager whose service never finishes updating; `inspect_error` is what it says about the
/// service before the stack is deployed.
fn reply(payload: &str, inspect_error: &str, deployed: &Cell<bool>) -> (i32, String) {
    let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
    if has(&["stack", "deploy"]) {
        deployed.set(true);
        return (0, String::new());
    }
    if has(&["info"]) {
        let info = json!({
            "LocalNodeState": "active", "ControlAvailable": true, "NodeID": "node1",
            "Cluster": { "ID": "cluster1" },
        });
        return (0, info.to_string());
    }
    if has(&["network", "inspect"]) {
        let network = json!([{ "Id": "n1", "Name": "x", "Driver": "overlay", "Scope": "swarm" }]);
        return (0, network.to_string());
    }
    if has(&["node", "inspect"]) {
        let node = json!([{
            "ID": "node1",
            "Spec": { "Role": "manager", "Availability": "active" },
            "Description": { "Hostname": "manager-1" },
            "Status": { "State": "ready" },
        }]);
        return (0, node.to_string());
    }
    if has(&["node", "ls"]) {
        return (0, json!({ "ID": "node1" }).to_string());
    }
    if has(&["service", "inspect"]) {
        if !deployed.get() {
            return (1, inspect_error.into());
        }
        let service = json!([{
            "ID": "svc1", "Version": { "Index": 5 },
            "Spec": { "Name": "s", "Mode": { "Replicated": { "Replicas": 1 } } },
            "UpdateStatus": { "State": "updating", "StartedAt": "t0" },
        }]);
        return (0, service.to_string());
    }
    (0, String::new())
}

/// Deploys, cancelling as soon as the stack is deployed; returns the commands the manager was sent.
async fn deploy_then_cancel(
    server: &Server,
    deployment: &Deployment,
    inspect_error: &str,
) -> laravel::Result<Vec<String>> {
    let deployed = Cell::new(false);
    let job = DeployService {
        deployment_id: deployment.id,
    }
    .handle();
    let answering = async {
        let mut cancelled = false;
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::server_id.eq(server.id))
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let (code, output) = reply(&command.payload, inspect_error, &deployed);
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
            if deployed.get() && !cancelled {
                let mut running = Deployment::query().find_or_fail(deployment.id).await?;
                update!(running {
                    status: DeploymentStatus::Cancelled
                })
                .await?;
                cancelled = true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    tokio::select! {
        done = job => done?,
        stopped = answering => stopped?,
    }

    Ok(AgentCommand::query()
        .filter(AgentCommand::server_id.eq(server.id))
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| command.payload.into_inner())
        .collect())
}

fn ran(commands: &[String], words: [&str; 2]) -> bool {
    commands
        .iter()
        .any(|command| words.iter().all(|word| command.contains(&format!("\"{word}\""))))
}

#[laravel::test]
async fn a_failed_inspect_stops_the_deploy_instead_of_treating_the_service_as_new(
    _app: Application,
) -> laravel::Result<()> {
    let (server, deployment) = fixture("inspect-blip").await?;
    let commands = deploy_then_cancel(&server, &deployment, "Cannot connect to the Docker daemon").await?;

    let deployment = Deployment::query().find_or_fail(deployment.id).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Failed, "{logs}");
    assert!(logs.contains("nothing was deployed"), "{logs}");
    assert!(!ran(&commands, ["stack", "deploy"]), "{commands:#?}");
    assert!(!ran(&commands, ["stack", "rm"]), "{commands:#?}");
    Ok(())
}

#[laravel::test]
async fn cancelling_the_first_deploy_of_a_missing_service_removes_its_stack(_app: Application) -> laravel::Result<()> {
    let (server, deployment) = fixture("brand-new").await?;
    let commands = deploy_then_cancel(&server, &deployment, "Status: Error: no such service").await?;

    let logs = Deployment::query().find_or_fail(deployment.id).await?.logs().await;
    assert!(ran(&commands, ["stack", "deploy"]), "{logs}");
    assert!(ran(&commands, ["stack", "rm"]), "{logs}\n{commands:#?}");
    Ok(())
}

#[laravel::test]
async fn an_unreadable_task_list_is_not_read_as_zero_replicas(_app: Application) -> laravel::Result<()> {
    let (server, _) = fixture("tasks-unread").await?;
    let docker = app::services::swarm::docker(&server).unwrap();
    let waiting = wait_replicas(&docker, "web", 0, Duration::ZERO);
    let answering = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::server_id.eq(server.id))
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, "Cannot connect to the Docker daemon").await?;
                update!(command {
                    status: AgentCommandStatus::Failed,
                    exit_code: Some(1),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    let outcome = tokio::select! {
        outcome = waiting => outcome,
        stopped = answering => return stopped,
    };

    let error = outcome.unwrap_err();
    assert!(error.contains("docker service ps failed"), "{error}");
    Ok(())
}
