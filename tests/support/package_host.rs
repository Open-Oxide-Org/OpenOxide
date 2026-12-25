//! A stand-in apt host that answers the queued scripts. Nothing runs on this machine.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, User, Workspace, WorkspaceRole};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};

pub const LOG: &str = "Reading package lists...\nDone\n";

#[derive(Clone, Copy)]
pub struct Host {
    pub release: &'static str,
    /// What `apt-get -s remove` prints.
    pub removes: &'static str,
    /// What `systemctl show` answers for the run's unit.
    pub unit: &'static str,
    pub shells: bool,
}

pub const UBUNTU: Host = Host {
    release: "ID=ubuntu\nID_LIKE=debian\n",
    removes: "Remv htop [3.0]\n",
    unit: "LoadState=loaded\nActiveState=active\nSubState=exited\nResult=success\nExecMainStatus=0\n",
    shells: true,
};

impl Host {
    fn answer(self, script: &str) -> (i32, String) {
        if !self.shells {
            return (1, "shell access is disabled on this host".into());
        }
        if script.contains("ostree-booted") {
            return (1, String::new());
        }
        let output = if script.contains("/etc/os-release") {
            self.release
        } else if script.contains("dpkg-query") {
            "ii \thtop\t3.0\tamd64\nii \tlibfoo\t1.0\tamd64\n"
        } else if script.contains("apt-get -s remove") {
            self.removes
        } else if script.contains("systemctl show") {
            self.unit
        } else if script.contains("boot_id") {
            "boot-1\n"
        } else if let Some((_, rest)) = script.split_once("skip=") {
            let skip = rest.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
            return (0, LOG.get(skip..).unwrap_or_default().to_string());
        } else {
            ""
        };
        (0, output.to_string())
    }
}

/// Drives `request` while answering the host's queued commands; returns the scripts it was sent.
pub async fn on_host<T>(server: &Server, host: Host, request: impl Future<Output = T>) -> (T, Vec<String>) {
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
                let (code, output) = host.answer(&script);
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

pub fn sent<'a>(scripts: &'a [String], needle: &str) -> Vec<&'a String> {
    scripts.iter().filter(|script| script.contains(needle)).collect()
}

pub async fn live_server(owner: &User) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        agent_connected_at: Some(laravel::now()),
        last_heartbeat_at: Some(laravel::now()),
        agent_version: Some("0.1.0"),
    })
    .await?;
    Ok(server)
}

/// A workspace server, its owner, and a plain member of the workspace.
pub async fn shared_server() -> laravel::Result<(User, User, Server)> {
    let owner = User::factory().create().await?;
    let mut member = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    let mut server = live_server(&owner).await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;
    Ok((owner, member, server))
}
