//! When a lost agent is repaired over SSH, and what the repair does. The host is a stand-in.

use std::sync::Mutex;

use app::actions::agent_auto_heal::{AgentHost, Skip, eligibility, heal};
use app::events::{AgentAutoHealed, AuditRecorded};
use app::jobs::{CheckAgentHeartbeat, RecoverAgent};
use app::models::{AgentStatus, AuditLog, Server, ServerStatus, ServerTransport, SshKey, User};
use async_trait::async_trait;
use laravel::event;
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use laravel::time::{Dates, ToSpan};

fn no_reconnect_wait() -> Application {
    app::testing::configure()
        .with_envs([("OPENOXIDE_AGENT_RECOVERY_WAIT_SECONDS", "0")])
        .create()
}

/// An enrolled server with a key whose agent went quiet `seconds` ago.
async fn lost_server(seconds: i64) -> laravel::Result<Server> {
    let owner = User::factory().create().await?;
    let key = create!(SshKey {
        user_id: owner.id,
        name: "recovery",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "key",
    })
    .await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "127.0.0.1",
        port: 1,
        ssh_key_id: Some(key.id),
    })
    .await?;
    update!(server {
        status: ServerStatus::Online,
        agent_version: Some("1.0.0"),
        agent_status: AgentStatus::Unreachable,
        agent_connected_at: Some(laravel::now().minus(1.hours())),
        last_heartbeat_at: Some(laravel::now().minus(seconds.seconds())),
    })
    .await?;
    Ok(server)
}

async fn fresh(server: &Server) -> laravel::Result<Server> {
    Server::query().find_or_fail(server.id).await
}

struct FakeHost {
    state: Option<&'static str>,
    reconnects: bool,
    calls: Mutex<Vec<&'static str>>,
}

impl FakeHost {
    fn new(state: Option<&'static str>) -> Self {
        Self {
            state,
            reconnects: true,
            calls: Mutex::default(),
        }
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }

    async fn repaired(&self, call: &'static str, server: &Server) -> Result<(), String> {
        self.calls.lock().unwrap().push(call);
        if self.reconnects {
            let mut server = fresh(server).await.map_err(|e| e.to_string())?;
            update!(server {
                agent_status: AgentStatus::Connected
            })
            .await
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[async_trait]
impl AgentHost for FakeHost {
    async fn service_state(&self, _server: &Server) -> Result<Option<String>, String> {
        Ok(self.state.map(str::to_string))
    }

    async fn restart(&self, server: &Server) -> Result<(), String> {
        self.repaired("restart", server).await
    }

    async fn reinstall(&self, server: &Server) -> Result<(), String> {
        self.repaired("reinstall", server).await
    }
}

async fn audit_outcomes() -> laravel::Result<Vec<String>> {
    Ok(AuditLog::query()
        .filter(AuditLog::action.eq("server.agent_auto_healed"))
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter_map(|entry| entry.metadata)
        .collect())
}

/// Runs the recovery job and checks it neither touched nor alerted about the host.
async fn assert_left_alone(app: &Application, server: &Server) -> laravel::Result<()> {
    app.job(RecoverAgent { server_id: server.id }).await.assert_succeeded();

    let after = fresh(server).await?;
    assert_eq!(after.last_agent_heal_at, server.last_agent_heal_at);
    assert_eq!(after.agent_error, None);
    assert!(audit_outcomes().await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn a_server_that_never_had_an_agent_is_skipped(app: Application) -> laravel::Result<()> {
    let mut server = lost_server(600).await?;
    update!(server {
        agent_version: None::<String>,
        agent_connected_at: None::<laravel::time::Timestamp>,
        last_heartbeat_at: None::<laravel::time::Timestamp>,
    })
    .await?;
    let queue = queue::fake();

    app.job(CheckAgentHeartbeat).await.assert_succeeded();

    queue.assert_nothing_pushed();
    assert_eq!(eligibility(&server), Err(Skip::NeverEnrolled));
    assert_left_alone(&app, &server).await
}

#[laravel::test]
async fn an_agent_away_for_a_minute_is_marked_but_not_repaired(app: Application) -> laravel::Result<()> {
    let mut server = lost_server(60).await?;
    update!(server {
        agent_status: AgentStatus::Connected
    })
    .await?;
    let queue = queue::fake();

    app.job(CheckAgentHeartbeat).await.assert_succeeded();

    queue.assert_not_pushed::<RecoverAgent>();
    let marked = fresh(&server).await?;
    assert_eq!(marked.agent_status, AgentStatus::Unreachable);
    assert_eq!(marked.recovery_attempts, 0);
    assert_eq!(eligibility(&marked), Err(Skip::WithinGrace));
    Ok(())
}

#[laravel::test]
async fn an_agent_away_past_the_grace_window_is_queued(app: Application) -> laravel::Result<()> {
    let server = lost_server(600).await?;
    let queue = queue::fake();

    app.job(CheckAgentHeartbeat).await.assert_succeeded();

    queue.assert_pushed_where::<RecoverAgent>(|job| job.server_id == server.id);
    assert_eq!(eligibility(&server), Ok(()));
    Ok(())
}

#[laravel::test]
async fn hosts_get_the_grace_window_after_the_panel_starts(app: Application) -> laravel::Result<()> {
    lost_server(600).await?;
    let started = laravel::now().timestamp().as_second() - 90;
    laravel::cache::put("agent:panel_started_at", started, 1.hour()).await?;
    let queue = queue::fake();

    app.job(CheckAgentHeartbeat).await.assert_succeeded();

    queue.assert_not_pushed::<RecoverAgent>();
    Ok(())
}

#[laravel::test]
async fn a_recently_repaired_server_waits_out_the_cooldown(app: Application) -> laravel::Result<()> {
    let mut server = lost_server(600).await?;
    update!(server {
        last_agent_heal_at: Some(laravel::now().minus(10.minutes()))
    })
    .await?;
    let mut server = fresh(&server).await?;

    assert_eq!(eligibility(&server), Err(Skip::CoolingDown));
    app.job(RecoverAgent { server_id: server.id }).await.assert_succeeded();

    let after = fresh(&server).await?;
    assert_eq!(after.last_agent_heal_at, server.last_agent_heal_at);
    assert_eq!(after.status, ServerStatus::Online);
    assert!(
        after.stale_alerted_at.is_some(),
        "an outage inside the cooldown still alerts"
    );
    assert!(audit_outcomes().await?.is_empty());

    update!(server {
        last_agent_heal_at: Some(laravel::now().minus(31.minutes()))
    })
    .await?;
    assert_eq!(eligibility(&server), Ok(()));
    Ok(())
}

#[laravel::test]
async fn an_opted_out_server_is_skipped_but_alerted(app: Application) -> laravel::Result<()> {
    let mut server = lost_server(600).await?;
    assert!(!server.agent_auto_heal_disabled, "repair is on by default");
    update!(server {
        agent_auto_heal_disabled: true
    })
    .await?;

    assert_eq!(eligibility(&server), Err(Skip::OptedOut));
    app.job(RecoverAgent { server_id: server.id }).await.assert_succeeded();

    let after = fresh(&server).await?;
    assert_eq!(after.last_agent_heal_at, None);
    assert_eq!(after.status, ServerStatus::Online);
    assert_eq!(after.agent_error.as_deref(), Skip::OptedOut.reason());
    assert!(audit_outcomes().await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn a_server_pinned_to_ssh_is_skipped(_app: Application) -> laravel::Result<()> {
    let mut server = lost_server(600).await?;
    update!(server {
        transport: ServerTransport::Ssh
    })
    .await?;

    assert_eq!(eligibility(&server), Err(Skip::SshTransport));
    Ok(())
}

#[laravel::test(app = no_reconnect_wait)]
async fn a_stopped_service_is_restarted_not_reinstalled(_app: Application) -> laravel::Result<()> {
    let events = event::fake();
    for state in ["inactive", "failed"] {
        let mut server = lost_server(600).await?;
        let host = FakeHost::new(Some(state));

        assert_eq!(heal(&mut server, &host).await, Ok(()));

        assert_eq!(host.calls(), ["restart"]);
        assert!(fresh(&server).await?.last_agent_heal_at.is_some());
    }
    events.assert_dispatched_times::<AgentAutoHealed>(2);
    events.assert_dispatched_times::<AuditRecorded>(2);
    Ok(())
}

#[laravel::test(app = no_reconnect_wait)]
async fn a_missing_install_is_reinstalled_and_audited(_app: Application) -> laravel::Result<()> {
    let mut server = lost_server(600).await?;
    let host = FakeHost::new(None);

    assert_eq!(heal(&mut server, &host).await, Ok(()));

    assert_eq!(host.calls(), ["reinstall"]);
    assert_eq!(audit_outcomes().await?, [r#"{"outcome":"reinstalled"}"#]);
    Ok(())
}

#[laravel::test(app = no_reconnect_wait)]
async fn a_repair_that_does_not_reconnect_is_audited_as_failed(_app: Application) -> laravel::Result<()> {
    let mut server = lost_server(600).await?;
    let host = FakeHost {
        reconnects: false,
        ..FakeHost::new(Some("failed"))
    };

    assert!(heal(&mut server, &host).await.is_err());

    assert_eq!(audit_outcomes().await?, [r#"{"outcome":"failed"}"#]);
    assert_eq!(eligibility(&fresh(&server).await?), Err(Skip::CoolingDown));
    Ok(())
}
