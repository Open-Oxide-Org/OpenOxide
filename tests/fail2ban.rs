//! The Fail2Ban endpoints against a stand-in host that answers the queued scripts. Nothing here
//! runs a command on this machine.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, AuditLog, Server, User, Workspace, WorkspaceRole};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

const PANEL: &str = "192.0.2.10";

fn panel() -> Application {
    app::testing::configure()
        .with_envs([
            ("OPENOXIDE_PUBLIC_IP", PANEL),
            ("OPENOXIDE_PUBLIC_URL", ""),
            ("APP_URL", "http://localhost"),
        ])
        .create()
}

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

#[derive(Default)]
struct Host {
    missing: bool,
    stopped: bool,
    banned: Vec<String>,
    ignored: Vec<String>,
    refuses_bans: bool,
}

impl Host {
    fn status(&self) -> String {
        format!(
            "Status for the jail: sshd\n|- Filter\n|  |- Currently failed:\t1\n|  |- Total failed:\t9\n\
             |  `- File list:\t/var/log/auth.log\n`- Actions\n   |- Currently banned:\t{0}\n   \
             |- Total banned:\t{0}\n   `- Banned IP list:\t{1}\n",
            self.banned.len(),
            self.banned.join(" ")
        )
    }

    fn ignore_list(&self) -> String {
        if self.ignored.is_empty() {
            return "No IP address/network is ignored\n".into();
        }
        let entries: Vec<String> = self.ignored.iter().map(|entry| format!("|- {entry}")).collect();
        format!("These IP addresses/networks are ignored:\n{}\n", entries.join("\n"))
    }

    fn answer(&mut self, script: &str) -> (i32, String) {
        let after = |verb: &str| {
            let rest = &script[script.find(verb)? + verb.len()..];
            rest.split(['"', ' ']).next().map(str::to_string)
        };
        let ok = |text: &str| (0, text.to_string());
        if script.contains("command -v") {
            return (i32::from(self.missing), String::new());
        }
        if script.contains("--with-time") && script.contains("status sshd") {
            return (0, format!("{}{}", self.status(), self.ignore_list()));
        }
        if let Some(ip) = after("set sshd unbanip ") {
            let before = self.banned.len();
            self.banned.retain(|held| *held != ip);
            return (0, format!("{}\n", before - self.banned.len()));
        }
        if let Some(ip) = after("set sshd banip ") {
            if self.refuses_bans {
                return (255, "ERROR NOK".into());
            }
            self.banned.push(ip);
            return ok("1\n");
        }
        if let Some(ip) = after("set sshd addignoreip ") {
            self.ignored.push(ip);
            return (0, self.ignore_list());
        }
        match () {
            () if script.contains("fail2ban-client ping") => (if self.stopped { 255 } else { 0 }, String::new()),
            () if script.contains("fail2ban-client --version") => ok("Fail2Ban v1.0.2\n"),
            () if script.contains("status sshd") => (0, self.status()),
            () if script.contains("fail2ban-client status") => {
                ok("Status\n|- Number of jail:\t1\n`- Jail list:\tsshd\n")
            }
            () if script.contains("get sshd ignoreip") => (0, self.ignore_list()),
            () if script.contains("ip -o addr show") => ok("2: eth0    inet 203.0.113.9/24 scope global eth0\n"),
            () if script.contains("sshd -T") => ok("port 22\n"),
            () if script.contains("ss -H -tn state established") => ok("0 0 203.0.113.9:22 198.51.100.50:4000\n"),
            () if script.contains("test -f") => (1, String::new()),
            () => (0, String::new()),
        }
    }
}

/// Drives `request` while answering the host's queued commands; returns the scripts it was sent.
async fn on_host<T>(server: &Server, host: &Mutex<Host>, request: impl Future<Output = T>) -> (T, Vec<String>) {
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
                let (code, output) = host.lock().unwrap().answer(&script);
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

fn changes(scripts: &[String]) -> Vec<&str> {
    const CHANGING: [&str; 5] = ["banip ", "addignoreip", "systemctl", "of=/etc/fail2ban", "mv -f"];
    scripts
        .iter()
        .filter(|script| !script.contains("--with-time"))
        .filter(|script| CHANGING.iter().any(|needle| script.contains(needle)))
        .map(String::as_str)
        .collect()
}

async fn audits() -> laravel::Result<Vec<(String, Option<String>)>> {
    Ok(AuditLog::query()
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("server.fail2ban"))
        .map(|log| (log.action, log.metadata))
        .collect())
}

#[laravel::test(app = panel)]
async fn members_and_outsiders_can_neither_read_nor_change_it(app: Application) -> laravel::Result<()> {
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
    let base = format!("/servers/{}/fail2ban", server.id);

    for user in [&member, &outsider] {
        app.get(&base).acting_as(user).await.assert_forbidden();
        app.put(&base)
            .acting_as(user)
            .json(json!({ "running": false }))
            .await
            .assert_forbidden();
        app.get(format!("{base}/jails/sshd"))
            .acting_as(user)
            .await
            .assert_forbidden();
        app.post(format!("{base}/jails/sshd/bans"))
            .acting_as(user)
            .json(json!({ "ip": "198.51.100.7" }))
            .await
            .assert_forbidden();
        app.delete(format!("{base}/jails/sshd/bans/198.51.100.7"))
            .acting_as(user)
            .await
            .assert_forbidden();
        app.post(format!("{base}/whitelist"))
            .acting_as(user)
            .await
            .assert_forbidden();
    }
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test(app = panel)]
async fn a_missing_or_stopped_service_is_a_state_not_an_error(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;

    for (host, state) in [
        (
            Host {
                missing: true,
                ..Host::default()
            },
            "missing",
        ),
        (
            Host {
                stopped: true,
                ..Host::default()
            },
            "stopped",
        ),
        (Host::default(), "running"),
    ] {
        let server = live_server(&owner).await?;
        let request = app.get(format!("/servers/{}/fail2ban", server.id)).acting_as(&owner);
        let (response, _) = on_host(&server, &Mutex::new(host), async { request.await }).await;
        response
            .assert_ok()
            .assert_json_path("state", "ready")
            .assert_json_path("report.service", state)
            .assert_json_path("report.panel_ips.0", PANEL);
        if state == "running" {
            response
                .assert_json_path("report.version", "1.0.2")
                .assert_json_path("report.jails.0.name", "sshd")
                .assert_json_path("report.jails.0.total_failed", 9)
                .assert_json_path("report.jails.0.panel_whitelisted", false);
        }
    }

    Ok(())
}

#[laravel::test(app = panel)]
async fn a_ban_and_an_unban_are_read_back_and_audited(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let host = Mutex::new(Host::default());
    let base = format!("/servers/{}/fail2ban/jails/sshd/bans", server.id);

    let request = app
        .post(&base)
        .acting_as(&owner)
        .json(json!({ "ip": "::ffff:198.51.100.7" }));
    let (response, _) = on_host(&server, &host, async { request.await }).await;
    response
        .assert_ok()
        .assert_json_path("message", "Banned 198.51.100.7 in sshd.");
    assert_eq!(host.lock().unwrap().banned, ["198.51.100.7"]);

    let request = app.delete(format!("{base}/198.51.100.7")).acting_as(&owner);
    let (response, _) = on_host(&server, &host, async { request.await }).await;
    response.assert_ok();
    assert!(host.lock().unwrap().banned.is_empty());

    let mut logged = audits().await?;
    logged.sort();
    assert_eq!(
        logged,
        [
            (
                "server.fail2ban_ip_banned".to_string(),
                Some("198.51.100.7 in sshd".to_string())
            ),
            (
                "server.fail2ban_ip_unbanned".to_string(),
                Some("198.51.100.7 in sshd".to_string())
            ),
        ]
    );

    Ok(())
}

#[laravel::test(app = panel)]
async fn a_ban_that_would_lock_someone_out_sends_no_command(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let host = Mutex::new(Host::default());
    let path = format!("/servers/{}/fail2ban/jails/sshd/bans", server.id);

    for (ip, code) in [
        (PANEL, "bans_panel"),
        ("203.0.113.9", "bans_server"),
        ("127.0.0.1", "bans_not_routable"),
        ("0.0.0.0", "bans_not_routable"),
        ("198.51.100.50", "bans_connected_ssh"),
    ] {
        let request = app.post(&path).acting_as(&owner).json(json!({ "ip": ip }));
        let (response, scripts) = on_host(&server, &host, async { request.await }).await;
        response.assert_status(409).assert_json_path("code", code);
        assert!(changes(&scripts).is_empty(), "{ip}: {scripts:?}");
    }
    for ip in ["notanip", "198.51.100.0/24"] {
        app.post(&path)
            .acting_as(&owner)
            .json(json!({ "ip": ip }))
            .await
            .assert_status(422);
    }
    assert!(audits().await?.is_empty());

    // A warning is answered by confirming; a refusal is not.
    for (ip, status) in [("198.51.100.50", 200), (PANEL, 409)] {
        let request = app
            .post(&path)
            .acting_as(&owner)
            .json(json!({ "ip": ip, "acknowledged": true }));
        let (response, _) = on_host(&server, &host, async { request.await }).await;
        response.assert_status(status);
    }

    Ok(())
}

#[laravel::test(app = panel)]
async fn a_ban_the_host_refuses_is_still_audited(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let host = Mutex::new(Host {
        refuses_bans: true,
        ..Host::default()
    });

    let request = app
        .post(format!("/servers/{}/fail2ban/jails/sshd/bans", server.id))
        .acting_as(&owner)
        .json(json!({ "ip": "198.51.100.7" }));
    let (response, _) = on_host(&server, &host, async { request.await }).await;

    response.assert_status(502).assert_json_path("code", "fail2ban_failed");
    let logged = audits().await?;
    assert_eq!(logged.len(), 1);
    assert!(
        logged[0]
            .1
            .as_deref()
            .unwrap()
            .starts_with("198.51.100.7 in sshd (failed: ")
    );

    Ok(())
}

#[laravel::test(app = panel)]
async fn an_unknown_jail_is_not_passed_to_the_host(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let base = format!("/servers/{}/fail2ban/jails", server.id);

    app.post(format!("{base}/--all/bans"))
        .acting_as(&owner)
        .json(json!({ "ip": "198.51.100.7" }))
        .await
        .assert_not_found();
    let request = app
        .post(format!("{base}/nope/bans"))
        .acting_as(&owner)
        .json(json!({ "ip": "198.51.100.7" }));
    let (response, scripts) = on_host(&server, &Mutex::new(Host::default()), async { request.await }).await;
    response.assert_status(404).assert_json_path("code", "unknown_jail");
    assert!(changes(&scripts).is_empty(), "{scripts:?}");

    Ok(())
}

#[laravel::test(app = panel)]
async fn whitelisting_writes_the_override_and_updates_the_running_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let host = Mutex::new(Host {
        banned: vec![PANEL.into()],
        ignored: vec!["127.0.0.0/8".into()],
        ..Host::default()
    });

    let request = app
        .post(format!("/servers/{}/fail2ban/whitelist", server.id))
        .acting_as(&owner);
    let (response, scripts) = on_host(&server, &host, async { request.await }).await;
    response.assert_ok();

    let written = scripts
        .iter()
        .find(|script| script.contains("of=/etc/fail2ban/jail.d/zz-openoxide.local"))
        .unwrap_or_else(|| panic!("nothing written: {scripts:?}"));
    // Quotes and backslashes are stripped above, so a newline reads as `n`.
    assert!(
        written.contains(&format!("[sshd]nignoreip = 127.0.0.0/8 {PANEL}n")),
        "{written}"
    );
    {
        let host = host.lock().unwrap();
        assert_eq!(host.ignored, ["127.0.0.0/8", PANEL]);
        assert!(host.banned.is_empty());
    }
    assert_eq!(
        audits().await?,
        [(
            "server.fail2ban_panel_whitelisted".to_string(),
            Some(format!("panel {PANEL}"))
        )]
    );

    Ok(())
}
