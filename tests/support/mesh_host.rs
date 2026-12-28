//! A stand-in host for the mesh: it answers the queued scripts of any server the way a fresh Ubuntu
//! machine would, remembers the files it was given, and records everything it was asked. Nothing
//! here runs a command on this machine.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, User, WireguardPeer};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};

pub async fn live_server(owner: &User, name: &str, ip: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: ip,
    })
    .await?;
    update!(server {
        workspace_id: owner.active_workspace_id,
        agent_status: AgentStatus::Connected,
        agent_connected_at: Some(laravel::now()),
        last_heartbeat_at: Some(laravel::now()),
        agent_version: Some("0.1.0"),
    })
    .await?;
    Ok(server)
}

/// One command as the host received it.
#[derive(Clone, Debug)]
pub struct Received {
    pub server_id: u64,
    pub script: String,
    pub stdin: Option<String>,
}

#[derive(Default)]
pub struct Host {
    /// A script containing the needle exits 1 on that server, printing the text.
    pub failing: Vec<(u64, &'static str, String)>,
    /// What `ss` lists on every server.
    pub listening: &'static str,
    /// Routes besides the default one.
    pub routes: &'static str,
    /// Servers that already have a tunnel configuration nobody here wrote.
    pub foreign: HashSet<u64>,
    pub handshakes: HashMap<u64, String>,
    pub transfers: HashMap<u64, String>,
    files: Mutex<HashSet<(u64, String)>>,
    running: Mutex<HashSet<u64>>,
    pub seen: Mutex<Vec<Received>>,
}

impl Host {
    pub fn scripts(&self, server_id: u64) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter(|command| command.server_id == server_id)
            .map(|command| command.script.clone())
            .collect()
    }

    pub fn ran(&self, server_id: u64, needle: &str) -> bool {
        self.scripts(server_id).iter().any(|script| script.contains(needle))
    }

    /// The last tunnel configuration written to this server.
    pub fn config(&self, server_id: u64) -> Option<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .rev()
            .filter(|command| command.server_id == server_id)
            .filter_map(|command| command.stdin.clone())
            .find(|stdin| stdin.starts_with("[Interface]"))
    }

    pub fn clear(&self) {
        self.seen.lock().unwrap().clear();
    }

    fn has(&self, server_id: u64, path: &str) -> bool {
        self.files.lock().unwrap().contains(&(server_id, path.to_string()))
    }

    async fn answer(&self, server_id: u64, script: &str) -> (i32, String) {
        if let Some((.., output)) = self
            .failing
            .iter()
            .find(|(id, needle, _)| *id == server_id && script.contains(needle))
        {
            return (1, output.clone());
        }
        let files = |script: &str| {
            let mut files = self.files.lock().unwrap();
            let words: Vec<&str> = script.split_whitespace().collect();
            match words.as_slice() {
                ["install", .., path] => {
                    files.insert((server_id, path.to_string()));
                }
                ["mv", "-f", from, to] => {
                    files.remove(&(server_id, from.to_string()));
                    files.insert((server_id, to.to_string()));
                }
                ["rm", .., path] => {
                    files.remove(&(server_id, path.to_string()));
                }
                _ => {}
            }
        };
        files(script);

        if script.starts_with("test -f /run/ostree-booted") {
            return (1, String::new());
        }
        if let Some(path) = script.strip_prefix("test -f ") {
            let foreign = self.foreign.contains(&server_id) && path == "/etc/wireguard/oxwg0.conf";
            return (i32::from(!foreign && !self.has(server_id, path)), String::new());
        }
        if script.contains("command -v") {
            let missing = ["ufw", "firewall-cmd", "iptables"]
                .iter()
                .any(|tool| script.contains(&format!("command -v {tool} ")));
            return (i32::from(missing), String::new());
        }
        if script.contains("os-release") {
            return (0, "ID=ubuntu\n".into());
        }
        if script.starts_with("ip route show") {
            return (0, format!("default via 203.0.113.1 dev eth0\n{}", self.routes));
        }
        if script.starts_with("ss ") {
            return (0, self.listening.to_string());
        }
        if script.contains("systemctl is-active wg-quick") {
            return (
                i32::from(!self.running.lock().unwrap().contains(&server_id)) * 3,
                String::new(),
            );
        }
        if script.contains("systemctl start wg-quick") {
            self.running.lock().unwrap().insert(server_id);
        }
        if script.contains("disable wg-quick") {
            self.running.lock().unwrap().remove(&server_id);
        }
        if script.starts_with("wg show oxwg0") || script.starts_with("ip -o -4 addr show dev oxwg0") {
            let peer = WireguardPeer::query()
                .filter(WireguardPeer::server_id.eq(Some(server_id)))
                .first()
                .await
                .unwrap();
            let output = match peer {
                Some(peer) if script.contains("public-key") => peer.public_key,
                Some(peer) if script.contains("addr show") => {
                    format!("5: oxwg0    inet {}/24 scope global oxwg0", peer.address)
                }
                _ if script.contains("latest-handshakes") => {
                    self.handshakes.get(&server_id).cloned().unwrap_or_default()
                }
                _ if script.contains("transfer") => self.transfers.get(&server_id).cloned().unwrap_or_default(),
                _ => String::new(),
            };
            return (0, output);
        }
        (0, String::new())
    }

    /// Drives `work` while answering the commands it queues for any server.
    pub async fn serve<T>(&self, work: impl Future<Output = T>) -> T {
        let answering = async {
            loop {
                let pending = AgentCommand::query()
                    .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                    .first()
                    .await
                    .unwrap();
                if let Some(mut command) = pending {
                    let payload: serde_json::Value = serde_json::from_str(&command.payload).unwrap();
                    let script = payload["script"].as_str().unwrap_or_default().replace(['\'', '\\'], "");
                    let stdin = payload["stdin"].as_str().map(str::to_string);
                    let (code, output) = self.answer(command.server_id, &script).await;
                    self.seen.lock().unwrap().push(Received {
                        server_id: command.server_id,
                        script,
                        stdin,
                    });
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
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        tokio::select! {
            output = work => output,
            () = answering => unreachable!(),
        }
    }
}

pub fn host() -> Arc<Host> {
    Arc::new(Host::default())
}
