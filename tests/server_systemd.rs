//! Who may see a server's units, and what may not be done to the critical ones.

mod support;

use app::models::{Server, ServerTransport, User};
use app::services::server::protected_units::{Protection, UnitAction, Verdict, protection_of, verdict};
use host_runner::service::HostConfig;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::service::UnitName;
use serde_json::json;
use support::{panel_listener, spawn_host, wait_until_live};

async fn server_of(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
        transport: ServerTransport::Agent,
    })
    .await
}

#[test]
fn critical_units_are_recognised_under_their_instances() {
    let panel = "panel-web";
    for (name, protection) in [
        ("sshd.service", Protection::Ssh),
        ("ssh@3.service", Protection::Ssh),
        ("openoxide-host.service", Protection::Agent),
        ("panel-web.service", Protection::Panel),
        ("docker.service", Protection::Docker),
        ("wg-quick@wg0.service", Protection::Network),
        ("systemd-journald.service", Protection::Systemd),
        ("systemd-reboot.service", Protection::Power),
    ] {
        assert_eq!(protection_of(name, panel), Some(protection), "{name}");
    }
    assert_eq!(protection_of("nginx.service", panel), None);
}

#[test]
fn critical_units_are_never_stopped_and_restart_only_when_acknowledged() {
    let unit = UnitName::parse("sshd.service").unwrap();
    let judge = |action| verdict(action, &unit, Some(Protection::Ssh));

    assert!(matches!(judge(UnitAction::Stop), Verdict::Refused(_)));
    assert!(matches!(judge(UnitAction::Disable), Verdict::Refused(_)));
    assert!(matches!(judge(UnitAction::Restart), Verdict::NeedsAcknowledgement(_)));
    assert_eq!(judge(UnitAction::Start), Verdict::Allowed);
    assert_eq!(verdict(UnitAction::Stop, &unit, None), Verdict::Allowed);
}

#[laravel::test]
async fn units_are_only_for_those_who_administer_the_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = server_of(&owner).await?;
    let base = format!("/servers/{}/systemd", server.id);

    for path in ["units", "timers", "units/nginx.service", "units/nginx.service/logs"] {
        app.get(format!("{base}/{path}"))
            .acting_as(&other)
            .await
            .assert_forbidden();
    }
    app.post(format!("{base}/units/nginx.service/actions"))
        .acting_as(&other)
        .json(json!({ "action": "stop" }))
        .await
        .assert_forbidden();

    Ok(())
}

// The server is offline, so these answers come before any host is asked.
#[laravel::test]
async fn refusals_are_decided_before_the_host_is_asked(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    let base = format!("/servers/{}/systemd/units", server.id);

    for (unit, action) in [("sshd.service", "stop"), ("docker.service", "disable")] {
        app.post(format!("{base}/{unit}/actions"))
            .acting_as(&owner)
            .json(json!({ "action": action }))
            .await
            .assert_forbidden();
    }
    app.post(format!("{base}/sshd.service/actions"))
        .acting_as(&owner)
        .json(json!({ "action": "restart" }))
        .await
        .assert_status(409)
        .assert_see("unit_critical");
    app.post(format!("{base}/multi-user.target/actions"))
        .acting_as(&owner)
        .json(json!({ "action": "stop" }))
        .await
        .assert_status(422);

    Ok(())
}

/// Reads only: this runs against the systemd of the machine running the tests.
#[laravel::test]
async fn a_live_host_lists_its_units_and_timers(app: Application) -> laravel::Result<()> {
    if !std::path::Path::new("/run/systemd/system").is_dir() {
        return Ok(());
    }
    let owner = User::factory().create().await?;
    let mut server = server_of(&owner).await?;
    update!(server {
        transport: ServerTransport::Agent
    })
    .await?;
    let panel = panel_listener().await;
    // No shells allowed: these are the host's typed calls.
    let _host = spawn_host(panel, server.id, "systemd-1", HostConfig::default()).await;
    wait_until_live(server.id).await;
    let base = format!("/servers/{}/systemd", server.id);

    let units = app
        .get(format!("{base}/units"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(units["state"], "ready", "{units}");
    assert!(!units["report"]["units"].as_array().unwrap().is_empty());

    let timers = app
        .get(format!("{base}/timers"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(timers["state"], "ready", "{timers}");

    app.get(format!("{base}/units/openoxide-no-such-unit.service"))
        .acting_as(&owner)
        .await
        .assert_status(502);

    Ok(())
}
