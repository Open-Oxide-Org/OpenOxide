//! Who holds a listening port, and who gets to see that. The host is a stand-in that answers the
//! queued scripts.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::http::dto::docker::{ContainerState, DockerContainer, DockerItem, DockerOwner};
use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, User, Workspace, WorkspaceRole};
use app::services::firewall::listening::{assign_containers, ingress_ports};
use app::services::log_files::{self, LogKind};
use app::services::server::inspection::{PortProtocol, parse_listening};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

const SOCKETS: &str = concat!(
    "tcp LISTEN 0 128 0.0.0.0:22 0.0.0.0:* users:((\"sshd\",pid=900,fd=3),(\"systemd\",pid=1,fd=50))\n",
    "tcp LISTEN 0 4096 0.0.0.0:8080 0.0.0.0:* users:((\"docker-proxy\",pid=1200,fd=4))\n",
    "tcp LISTEN 0 4096 127.0.0.1:8080 0.0.0.0:* users:((\"node\",pid=1300,fd=4))\n",
    "tcp LISTEN 0 4096 [::]:5432 [::]:*\n",
);

fn container(name: &str, owner: DockerOwner, ports: &[&str]) -> DockerContainer {
    DockerContainer {
        item: DockerItem {
            id: name.into(),
            name: name.into(),
            owner,
            used_by: Vec::new(),
            locked: None,
        },
        state: ContainerState::Running,
        health: None,
        image: "nginx".into(),
        ports: ports.iter().map(|port| port.to_string()).collect(),
        started_at: None,
    }
}

#[test]
fn the_process_is_read_from_each_socket_and_init_is_passed_over() {
    let sockets = parse_listening(SOCKETS);
    let ssh = &sockets[0];

    assert_eq!((ssh.process.as_deref(), ssh.pid), (Some("sshd"), Some(900)));
    let unnamed = sockets.iter().find(|socket| socket.port == 5432).unwrap();
    assert_eq!((unnamed.process.as_deref(), unnamed.pid), (None, None));
}

#[test]
fn a_published_port_names_its_container_but_not_another_process_on_the_same_number() {
    let mut sockets = parse_listening(SOCKETS);
    let owner = DockerOwner::Service {
        id: 7,
        name: "web".into(),
    };

    assign_containers(
        &mut sockets,
        &[container(
            "openoxide-svc-7",
            owner,
            &["0.0.0.0:8080->80/tcp", "9000/tcp"],
        )],
    );

    let held = |address: &str| {
        let socket = sockets
            .iter()
            .find(|socket| socket.port == 8080 && socket.address == address)
            .unwrap();
        socket.container.clone()
    };
    assert_eq!(held("0.0.0.0").unwrap().service.unwrap().name, "web");
    assert_eq!(held("127.0.0.1"), None);
}

#[test]
fn ingress_ports_are_read_from_the_service_listing() {
    let ports = ingress_ports("*:8080->80/tcp, *:9000-9001->9000-9001/udp");

    assert!(ports.contains(&(8080, PortProtocol::Tcp)));
    assert!(ports.contains(&(9001, PortProtocol::Udp)));
    assert_eq!(ports.len(), 3);
}

fn answer(script: &str) -> (i32, String) {
    if script.contains("command -v") {
        return (1, String::new());
    }
    if script.contains("-ltnup") {
        return (0, SOCKETS.to_string());
    }
    if script.contains("user:32=") {
        return (0, "  900 root\n 1200 root\n 1300 deploy\n".to_string());
    }
    (0, String::new())
}

/// Drives `request` while answering the host's queued commands.
async fn on_host<T>(server: &Server, request: impl Future<Output = T>) -> (T, Vec<String>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server_id = server.id;
    let answering = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::server_id.eq(server_id))
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .first()
                .await
                .unwrap();
            if let Some(mut command) = pending {
                let script = command.payload.replace(['\'', '\\'], "");
                let (code, output) = answer(&script);
                seen.lock().unwrap().push(script);
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &output).await.unwrap();
                update!(command {
                    status: AgentCommandStatus::Succeeded,
                    exit_code: Some(code),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await
                .unwrap();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let response = tokio::select! {
        response = request => response,
        () = answering => unreachable!(),
    };
    let seen = seen.lock().unwrap().clone();
    (response, seen)
}

#[laravel::test]
async fn only_admins_are_told_which_process_holds_a_port(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut member = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
    })
    .await?;
    update!(server {
        workspace_id: Some(workspace.id),
        agent_status: AgentStatus::Connected,
        agent_connected_at: Some(laravel::now()),
        last_heartbeat_at: Some(laravel::now()),
        agent_version: Some("0.1.0"),
    })
    .await?;
    let path = format!("/servers/{}/firewall", server.id);

    let (response, _) = on_host(&server, app.get(&path).acting_as(&owner).into_future()).await;
    response
        .assert_ok()
        .assert_json_path("report.listening.0.process", "sshd")
        .assert_json_path("report.listening.0.pid", 900)
        .assert_json_path("report.listening.0.user", "root");

    // Served from the cache the administrator just filled.
    let (response, _) = on_host(&server, app.get(&path).acting_as(&member).into_future()).await;
    response
        .assert_ok()
        .assert_json_path("report.listening.0.port", 22)
        .assert_json_path("report.listening.0.process", ())
        .assert_json_path("report.listening.0.pid", ())
        .assert_json_path("report.listening.0.user", ());

    Ok(())
}
