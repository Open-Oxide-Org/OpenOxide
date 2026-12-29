//! Moving a panel and its hosts from the gRPC releases (up to v0.1.24), which used a toolbox
//! container, to the `iroh` link and host-installed tools.

use std::sync::{Arc, Mutex};

use app::actions::agent_auto_heal::{AgentHost, heal};
use app::actions::system_update;
use app::models::{AgentStatus, Server, SshKey, User};
use app::services::agent::{self, releases};
use app::services::server::host_tools;
use app::services::update::{AgentOutcome, AgentState, Phase, Run};
use async_trait::async_trait;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::{Dates, ToSpan};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use tokio::sync::mpsc;

fn migrating_app() -> Application {
    let dir = tempfile::tempdir().unwrap().keep().to_string_lossy().into_owned();
    app::testing::configure()
        .with_envs([
            ("OPENOXIDE_UPDATE_DIR", dir.as_str()),
            ("OPENOXIDE_AGENT_RECOVERY_WAIT_SECONDS", "0"),
            // Long enough that waiting for a retired host would fail the test.
            ("AGENT_RECONNECT_TIMEOUT_SECS", "60"),
            ("OPENOXIDE_IROH_BIND", ""),
            ("OPENOXIDE_TUNNEL_LISTEN", "0.0.0.0:7443"),
            ("OPENOXIDE_PUBLIC_URL", "https://panel.example.com"),
        ])
        .create()
}

/// A server as a v0.1.24 panel left it: connected over gRPC moments ago.
async fn grpc_server(user: &User, name: &str, keyed: bool) -> laravel::Result<Server> {
    let key_id = match keyed {
        true => Some(
            create!(SshKey {
                user_id: user.id,
                name: name,
                public_key: "ssh-ed25519 AAAA",
                private_key_encrypted: "key",
            })
            .await?
            .id,
        ),
        false => None,
    };
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut server = create!(Server {
        user_id: user.id,
        name: name,
        host: "127.0.0.1",
        port: i32::from(closed),
        ssh_key_id: key_id,
    })
    .await?;
    update!(server {
        agent_protocol: "grpc",
        agent_status: AgentStatus::Connected,
        agent_version: Some("0.1.24"),
        agent_arch: Some("x86_64"),
        agent_connected_at: Some(laravel::now().minus(1.hours())),
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    Ok(server)
}

#[laravel::test(app = migrating_app)]
async fn a_grpc_host_is_not_live_so_the_panel_reaches_it_over_ssh(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let server = grpc_server(&user, "edge", false).await?;

    assert!(agent::speaks_retired_protocol(&server));
    assert!(!agent::is_live(&server));
    Ok(())
}

#[laravel::test(app = migrating_app)]
async fn the_old_tunnel_setting_still_opens_the_listener(_app: Application) -> laravel::Result<()> {
    assert_eq!(releases::panel_address().as_deref(), Some("panel.example.com:7443"));
    Ok(())
}

#[laravel::test(app = migrating_app)]
async fn an_update_reinstalls_grpc_hosts_at_once_instead_of_waiting_for_them(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let root = tempfile::tempdir()?;
    let staged = root.path().join("storage/app/agent/x86_64");
    std::fs::create_dir_all(&staged)?;
    std::fs::write(staged.join("openoxide-host"), b"\x7fELF-iroh")?;

    let mut run = Run::new("v0.1.24", "v0.2.0", "admin@example.com");
    run.phase = Phase::Agents;
    for (name, keyed) in [("keyed", true), ("enrolled", false)] {
        let server = grpc_server(&user, name, keyed).await?;
        run.agents.push(AgentOutcome {
            server_id: server.id,
            name: server.name,
            state: AgentState::Pending,
            detail: None,
        });
    }
    let store = app::services::update::store();
    store.begin(&run).unwrap();

    system_update::update_agents(&store, root.path()).await?;

    let run = store.current().unwrap();
    assert_eq!(run.phase, Phase::Completed);
    // SSH was tried: nothing listens on that port.
    assert_eq!(run.agents[0].state, AgentState::Failed, "{:?}", run.agents[0].detail);
    assert_eq!(run.agents[1].state, AgentState::Skipped);
    assert!(run.agents[1].detail.as_deref().unwrap().contains("join token"));

    let release = releases::latest_for("x86_64").await?.unwrap();
    laravel::storage::disk(&release.disk)?
        .delete(&release.storage_path)
        .await?;
    Ok(())
}

/// Records which repair was chosen.
#[derive(Default)]
struct Repairs(Mutex<Vec<&'static str>>);

#[async_trait]
impl AgentHost for Repairs {
    async fn service_state(&self, _server: &Server) -> Result<Option<String>, String> {
        Ok(Some("active".into()))
    }

    async fn restart(&self, _server: &Server) -> Result<(), String> {
        self.0.lock().unwrap().push("restart");
        Ok(())
    }

    async fn reinstall(&self, _server: &Server) -> Result<(), String> {
        self.0.lock().unwrap().push("reinstall");
        Ok(())
    }
}

#[laravel::test(app = migrating_app)]
async fn a_running_grpc_host_is_reinstalled_not_restarted(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let mut server = grpc_server(&user, "edge", true).await?;
    let repairs = Repairs::default();

    // The fake never dials back, so only the chosen repair matters here.
    let _ = heal(&mut server, &repairs).await;

    assert_eq!(*repairs.0.lock().unwrap(), ["reinstall"]);
    Ok(())
}

/// A host with `present` programs, whose package installs fail for `broken`.
#[derive(Debug)]
struct ToolHost {
    present: &'static [&'static str],
    broken: &'static str,
    commands: Mutex<Vec<String>>,
}

#[async_trait]
impl AgentTransport for ToolHost {
    async fn execute(&self, request: AgentCommandRequest, _: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        // A lookup is one `command -v`; an install script arrives on the shell's input.
        let command = format!(
            "{} {}\n{}",
            request.program,
            request.args.join(" "),
            String::from_utf8_lossy(&request.stdin)
        );
        self.commands.lock().unwrap().push(command.clone());
        let failed = match request.stdin.is_empty() {
            true => !self
                .present
                .iter()
                .any(|tool| command.contains(&format!("command -v {tool} "))),
            false => command.contains(self.broken),
        };
        Ok(i32::from(failed))
    }
}

async fn migrate_tools(present: &'static [&'static str]) -> (Vec<&'static str>, Vec<String>) {
    let host = Arc::new(ToolHost {
        present,
        broken: "rclone",
        commands: Mutex::default(),
    });
    let executor = CommandExecutor::Agent(AgentExecutor::new(host.clone()));
    let missing = host_tools::install_missing(&executor).await;
    let commands = host.commands.lock().unwrap().clone();
    (missing, commands)
}

#[tokio::test]
async fn a_host_with_every_tool_has_nothing_installed() {
    let all = &[
        "curl", "git", "ssh", "openssl", "tar", "unzip", "rclone", "nixpacks", "railpack", "pack",
    ];
    let (missing, commands) = migrate_tools(all).await;

    assert!(missing.is_empty(), "{missing:?} {commands:?}");
    assert_eq!(commands.len(), all.len(), "{commands:?}");
}

#[tokio::test]
async fn a_toolbox_era_host_gets_each_missing_tool_and_one_failure_costs_only_that_tool() {
    let (missing, commands) = migrate_tools(&["curl", "ssh"]).await;

    assert_eq!(missing, ["rclone"], "{commands:?}");
    for tool in ["git", "nixpacks", "pack"] {
        let announced = format!("Installing {tool}...");
        assert!(commands.iter().any(|c| c.contains(&announced)), "{tool}: {commands:?}");
    }
    // Upgrading must never touch Docker or a running service.
    assert!(
        !commands.iter().any(|c| c.contains("docker") || c.contains("systemctl")),
        "{commands:?}"
    );
    let warning = host_tools::missing_warning(&missing).unwrap();
    assert!(warning.contains("rclone"), "{warning}");
}
