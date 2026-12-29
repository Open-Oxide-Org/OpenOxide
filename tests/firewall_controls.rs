//! The firewall endpoints against a stand-in host that answers the queued scripts. Nothing here
//! runs a command on this machine.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, AuditLog, Server, SshKey, User, Workspace, WorkspaceRole,
};
use app::services::log_files::{self, LogKind};
use app::services::server::snapshot::{self, Kind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::{Dates, ToSpan};
use serde_json::json;

async fn live_server(owner: &User) -> laravel::Result<Server> {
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

/// A ufw host, reduced to what the panel asks it.
#[derive(Clone, Copy)]
struct Host {
    active: bool,
    rules: &'static str,
}

impl Host {
    fn answer(self, script: &str) -> (i32, String) {
        if self.rules == FIREWALLD {
            return firewalld_answer(script);
        }
        if script.contains("command -v") {
            return (i32::from(!script.contains("command -v ufw")), String::new());
        }
        if script.contains("ufw status verbose") {
            let status = if self.active {
                "Status: active\nDefault: deny (incoming), allow (outgoing), disabled (routed)\n"
            } else {
                "Status: inactive\n"
            };
            return (0, status.to_string());
        }
        if script.contains("ufw show added") {
            return (0, format!("Added user rules:\n{}", self.rules));
        }
        if script.contains("sshd -T") {
            return (0, "port 22\n".to_string());
        }
        (0, String::new())
    }
}

/// A host with a stopped firewalld whose zone allows nothing.
fn firewalld_answer(script: &str) -> (i32, String) {
    if script.contains("command -v") {
        return (i32::from(!script.contains("command -v firewall-cmd")), String::new());
    }
    if script.contains("firewall-cmd --state") {
        return (252, "not running\n".to_string());
    }
    let output = if script.contains("--get-default-zone") {
        "public\n"
    } else if script.contains("--list-all") {
        "public\n  target: default\n  services: \n  ports: \n"
    } else if script.contains("sshd -T") {
        "port 22\n"
    } else {
        ""
    };
    (0, output.to_string())
}

/// Drives `request` while answering the host's queued commands; returns the scripts it was sent.
async fn on_host<T>(server: &Server, host: Host, request: impl Future<Output = T>) -> (T, Vec<String>) {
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

/// The commands that change a host, out of everything the panel asked it.
fn changes(scripts: &[String]) -> Vec<&str> {
    const CHANGING: [&str; 7] = [
        "ufw prepend",
        "ufw allow",
        "ufw deny",
        "ufw --force",
        "ufw disable",
        "systemd-run",
        "systemctl",
    ];
    scripts
        .iter()
        .filter(|script| CHANGING.iter().any(|needle| script.contains(needle)))
        .map(String::as_str)
        .collect()
}

const FIREWALLD: &str = "firewalld";

const STOPPED: Host = Host {
    active: false,
    rules: "ufw allow 80/tcp\n",
};
const RUNNING: Host = Host {
    active: true,
    rules: "ufw allow 22/tcp\nufw allow 80/tcp\n",
};

async fn audit_actions() -> laravel::Result<Vec<(String, Option<String>)>> {
    Ok(AuditLog::query()
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("server.firewall"))
        .map(|log| (log.action, log.metadata))
        .collect())
}

#[laravel::test]
async fn members_read_the_firewall_but_only_admins_change_it(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut member = User::factory().create().await?;
    let outsider = User::factory().create().await?;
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
    let base = format!("/servers/{}", server.id);
    let rule = json!({ "action": "allow", "port": 443, "protocol": "tcp" });

    for user in [&member, &outsider] {
        app.put(format!("{base}/firewall"))
            .acting_as(user)
            .json(json!({ "enabled": true }))
            .await
            .assert_forbidden();
        app.post(format!("{base}/firewall/rules"))
            .acting_as(user)
            .json(rule.clone())
            .await
            .assert_forbidden();
        app.delete(format!("{base}/firewall/rules/abc"))
            .acting_as(user)
            .await
            .assert_forbidden();
    }
    app.get(&base)
        .acting_as(&member)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("canAdminister", false);
    app.get(&base)
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("canAdminister", true);
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn an_admin_adds_a_rule_and_it_is_audited(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let before = snapshot::cache_key(server.id, Kind::Firewall).await?;
    let request = app
        .post(format!("/servers/{}/firewall/rules", server.id))
        .acting_as(&owner)
        .json(json!({ "action": "allow", "port": 443, "protocol": "tcp", "source": "10.0.0.0/8" }));
    let (response, scripts) = on_host(&server, RUNNING, async { request.await }).await;
    response.assert_ok();

    assert_eq!(changes(&scripts).len(), 1, "{scripts:?}");
    assert!(changes(&scripts)[0].contains("ufw prepend allow proto tcp from 10.0.0.0/8 to any port 443"));
    assert_eq!(
        audit_actions().await?,
        [(
            "server.firewall_rule_added".to_string(),
            Some("allow 443/tcp from 10.0.0.0/8".to_string())
        )]
    );
    assert_ne!(snapshot::cache_key(server.id, Kind::Firewall).await?, before);

    Ok(())
}

#[laravel::test]
async fn a_deny_over_a_protected_port_sends_no_command(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let path = format!("/servers/{}/firewall", server.id);

    let request = app
        .post(format!("{path}/rules"))
        .acting_as(&owner)
        .json(json!({ "action": "deny", "port": 1, "port_end": 65535, "protocol": "tcp" }));
    let (response, scripts) = on_host(&server, RUNNING, async { request.await }).await;
    response.assert_status(409).assert_json_path("code", "protected_port");
    assert!(changes(&scripts).is_empty(), "{scripts:?}");
    assert!(audit_actions().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn enabling_opens_ssh_arms_a_rollback_and_disarms_it(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;

    let request = app
        .put(format!("/servers/{}/firewall", server.id))
        .acting_as(&owner)
        .json(json!({ "enabled": true, "allow_ssh": true }));
    let (response, scripts) = on_host(&server, STOPPED, async { request.await }).await;
    response.assert_ok();

    let sent = changes(&scripts);
    let position = |needle: &str| {
        sent.iter()
            .position(|script| script.contains(needle))
            .unwrap_or_else(|| panic!("no `{needle}` in {sent:?}"))
    };
    assert!(position("ufw prepend allow 22/tcp") < position("systemd-run"));
    assert!(position("--on-active=60s") < position("ufw --force enable"));
    let disarm = sent
        .iter()
        .rposition(|script| script.contains("systemctl stop openoxide-fw-rollback.timer"))
        .unwrap();
    assert!(disarm > position("ufw --force enable"));
    assert_eq!(
        audit_actions().await?,
        [(
            "server.firewall_enabled".to_string(),
            Some("firewall enabled, allow 22/tcp from any, allow 7443/udp from any".to_string())
        )]
    );

    Ok(())
}

#[laravel::test]
async fn a_failed_verification_leaves_the_rollback_armed(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = live_server(&owner).await?;
    let key = create!(SshKey {
        user_id: owner.id,
        name: "key",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "not a key",
    })
    .await?;
    // Nothing listens on this port, so the fresh SSH connection cannot be made.
    update!(server {
        ssh_key_id: Some(key.id),
        host: "127.0.0.1",
        port: 1,
    })
    .await?;

    let request = app
        .put(format!("/servers/{}/firewall", server.id))
        .acting_as(&owner)
        .json(json!({ "enabled": true }));
    let host = Host {
        active: false,
        rules: "ufw allow 22/tcp\nufw allow 1/tcp\n",
    };
    let (response, scripts) = on_host(&server, host, async { request.await }).await;
    response.assert_status(502).assert_json_path("code", "firewall_failed");

    let enabled = scripts
        .iter()
        .position(|script| script.contains("ufw --force enable"))
        .unwrap();
    assert!(
        !scripts[enabled..]
            .iter()
            .any(|script| script.contains("openoxide-fw-rollback.timer"))
    );
    let audit = audit_actions().await?;
    assert!(audit[0].1.as_deref().unwrap().contains("failed"), "{audit:?}");

    Ok(())
}

#[laravel::test]
async fn deleting_goes_by_the_rule_itself_and_refuses_a_stale_one(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let base = format!("/servers/{}/firewall", server.id);

    let request = app.get(&base).acting_as(&owner);
    let (response, _) = on_host(&server, RUNNING, async { request.await }).await;
    let body: serde_json::Value = response.assert_ok().json();
    let fingerprint = |index: usize| {
        body["report"]["rules"][index]["fingerprint"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let request = app.delete(format!("{base}/rules/{}", fingerprint(1))).acting_as(&owner);
    let (response, scripts) = on_host(&server, RUNNING, async { request.await }).await;
    response.assert_ok();
    assert_eq!(changes(&scripts).len(), 1, "{scripts:?}");
    assert!(changes(&scripts)[0].contains("ufw --force delete allow 80/tcp"));

    let request = app.delete(format!("{base}/rules/{}", fingerprint(0))).acting_as(&owner);
    let (response, scripts) = on_host(&server, RUNNING, async { request.await }).await;
    response.assert_status(409).assert_json_path("code", "protected_port");
    assert!(changes(&scripts).is_empty());

    let request = app
        .delete(format!("{base}/rules/0123456789abcdef01234567"))
        .acting_as(&owner);
    let (response, scripts) = on_host(&server, RUNNING, async { request.await }).await;
    response.assert_status(409).assert_json_path("code", "rules_changed");
    assert!(changes(&scripts).is_empty());

    Ok(())
}

#[laravel::test]
async fn a_busy_server_is_left_alone(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = live_server(&owner).await?;
    update!(server {
        operation_owner: Some("setup"),
        operation_lease_until: Some(laravel::now().plus(5.minutes())),
    })
    .await?;

    app.put(format!("/servers/{}/firewall", server.id))
        .acting_as(&owner)
        .json(json!({ "enabled": false }))
        .await
        .assert_status(409)
        .assert_json_path("code", "server_busy");
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn bad_ports_and_sources_are_rejected(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;

    for rule in [
        json!({ "action": "allow", "port": 0, "protocol": "tcp" }),
        json!({ "action": "allow", "port": 90, "port_end": 80, "protocol": "tcp" }),
        json!({ "action": "allow", "port": 80, "port_end": 90 }),
        json!({ "action": "allow", "port": 80, "source": "example.com" }),
        json!({ "action": "reject", "port": 80 }),
        json!({ "action": "allow" }),
    ] {
        app.post(format!("/servers/{}/firewall/rules", server.id))
            .acting_as(&owner)
            .json(rule.clone())
            .await
            .assert_unprocessable();
    }
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

/// firewalld answers 252 while stopped; that is a firewall to start, not one that cannot be read.
#[laravel::test]
async fn a_stopped_firewalld_is_shown_inactive_and_opens_ssh_offline_before_starting(
    app: Application,
) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let path = format!("/servers/{}/firewall", server.id);
    let host = Host {
        active: false,
        rules: FIREWALLD,
    };

    let request = app.get(&path).acting_as(&owner);
    let (response, _) = on_host(&server, host, async { request.await }).await;
    response
        .assert_ok()
        .assert_json_path("state", "ready")
        .assert_json_path("report.kind", "firewalld")
        .assert_json_path("report.active", false);

    let request = app
        .put(&path)
        .acting_as(&owner)
        .json(json!({ "enabled": true, "allow_ssh": true }));
    let (response, scripts) = on_host(&server, host, async { request.await }).await;
    response.assert_ok();
    let position = |needle: &str| scripts.iter().position(|script| script.contains(needle)).unwrap();
    assert!(position("firewall-offline-cmd --zone=public --add-port=22/tcp") < position("systemd-run"));
    assert!(position("systemd-run") < position("systemctl --now enable firewalld"));

    Ok(())
}

/// Enables ufw with no flag asked for and returns what the host was sent.
async fn enable_as_swarm_node(app: &Application, server: &Server, owner: &User) -> Vec<String> {
    let request = app
        .put(format!("/servers/{}/firewall", server.id))
        .acting_as(owner)
        .json(json!({ "enabled": true }));
    let (response, scripts) = on_host(server, STOPPED, async { request.await }).await;
    response.assert_ok();
    scripts
}

async fn swarm_server(owner: &User, role: &str, host: &str, node: &str) -> laravel::Result<Server> {
    let mut server = live_server(owner).await?;
    update!(server {
        host: host,
        swarm_state: Some("active"),
        swarm_role: Some(role),
        swarm_node_id: Some(node),
        swarm_cluster_id: Some("cluster-1"),
    })
    .await?;
    Ok(server)
}

#[laravel::test]
async fn a_swarm_of_one_opens_no_cluster_ports(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = swarm_server(&owner, "manager", "203.0.113.9", "a").await?;

    let scripts = enable_as_swarm_node(&app, &server, &owner).await;

    for port in ["2377", "7946", "4789"] {
        assert!(
            !scripts.iter().any(|script| script.contains(port)),
            "{port}: {scripts:?}"
        );
    }
    for rule in [
        "allow 22/tcp comment SSH",
        "allow 7443/udp comment OpenOxide agent (iroh UDP)",
    ] {
        assert!(
            scripts.iter().any(|script| script.contains(rule)),
            "{rule}: {scripts:?}"
        );
    }

    Ok(())
}

#[laravel::test]
async fn a_swarm_node_opens_cluster_ports_to_its_peers_only(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let manager = swarm_server(&owner, "manager", "203.0.113.9", "a").await?;
    let worker = swarm_server(&owner, "worker", "203.0.113.10", "b").await?;
    let peer_rules = |peer: &str, port: &str, protocol: &str, comment: &str| {
        format!("allow proto {protocol} from {peer} to any port {port} comment {comment}")
    };
    let shared = [
        ("7946", "tcp", "Docker Swarm discovery"),
        ("7946", "udp", "Docker Swarm discovery"),
        ("4789", "udp", "Docker Swarm overlay (VXLAN)"),
    ];

    for (server, peer) in [(&manager, "203.0.113.10"), (&worker, "203.0.113.9")] {
        let scripts = enable_as_swarm_node(&app, server, &owner).await;
        let enabled = scripts
            .iter()
            .position(|script| script.contains("ufw --force enable"))
            .unwrap();
        let opened = |rule: &str| scripts[..enabled].iter().any(|script| script.contains(rule));

        for (port, protocol, comment) in shared {
            assert!(
                opened(&peer_rules(peer, port, protocol, comment)),
                "{port}: {scripts:?}"
            );
        }
        let management = peer_rules(peer, "2377", "tcp", "Docker Swarm management");
        assert_eq!(opened(&management), server.id == manager.id, "{scripts:?}");
        assert!(!scripts.iter().any(|script| {
            ["allow 2377", "allow 7946", "allow 4789"]
                .iter()
                .any(|open| script.contains(open))
        }));
    }

    Ok(())
}

#[laravel::test]
async fn a_firewall_is_not_enabled_past_a_node_with_no_known_address(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let worker = swarm_server(&owner, "worker", "203.0.113.10", "b").await?;

    let request = app
        .put(format!("/servers/{}/firewall", worker.id))
        .acting_as(&owner)
        .json(json!({ "enabled": true }));
    let (response, scripts) = on_host(&worker, STOPPED, async { request.await }).await;

    response
        .assert_status(409)
        .assert_json_path("code", "firewall_unavailable");
    assert!(changes(&scripts).is_empty(), "{scripts:?}");

    Ok(())
}

#[laravel::test]
async fn the_report_marks_protected_rules(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;

    let request = app.get(format!("/servers/{}/firewall", server.id)).acting_as(&owner);
    let (response, _) = on_host(&server, RUNNING, async { request.await }).await;
    response
        .assert_ok()
        .assert_json_path("report.rules.0.protected", true)
        .assert_json_path("report.rules.1.protected", false);

    Ok(())
}
