//! Package runs and the package endpoints against a stand-in host.

#[path = "support/package_host.rs"]
mod package_host;

use app::actions::server_leases;
use app::jobs::RunPackageOperation;
use app::jobs::run_package_operation::resume_package_runs;
use app::models::{AuditLog, PackageRunStatus, Server, ServerPackageRun, User};
use app::services::server::inspection::{UpdateManager, parse_updates};
use laravel::model::update;
use laravel::testing::prelude::*;
use laravel::time::{Dates, ToSpan};
use package_host::{Host, LOG, UBUNTU, live_server, on_host, sent, shared_server};
use serde_json::{Value, json};

async fn audits() -> laravel::Result<Vec<(String, Option<String>)>> {
    Ok(AuditLog::query()
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("server.package"))
        .map(|log| (log.action, log.metadata))
        .collect())
}

async fn request(app: &Application, user: &User, server: &Server, body: Value) -> laravel::Result<ServerPackageRun> {
    app.post(format!("/servers/{}/package-runs", server.id))
        .acting_as(user)
        .json(body)
        .await
        .assert_status(202);
    Ok(ServerPackageRun::query()
        .order_by(ServerPackageRun::id.desc())
        .first()
        .await?
        .expect("a run"))
}

async fn work(server: &Server, host: Host, run_id: u64) -> (ServerPackageRun, Vec<String>) {
    let (result, scripts) = on_host(server, host, RunPackageOperation { run_id }.handle()).await;
    result.unwrap();
    (ServerPackageRun::find(run_id).await.unwrap().unwrap(), scripts)
}

async fn is_leased(server: &Server) -> laravel::Result<bool> {
    Ok(server_leases::is_held(&Server::query().find_or_fail(server.id).await?))
}

#[laravel::test]
async fn members_look_but_only_admins_change_packages(app: Application) -> laravel::Result<()> {
    let queue = laravel::queue::fake();
    let (_, member, server) = shared_server().await?;
    let outsider = User::factory().create().await?;
    let base = format!("/servers/{}", server.id);

    for user in [&member, &outsider] {
        app.post(format!("{base}/package-runs"))
            .acting_as(user)
            .json(json!({ "operation": "upgrade_all" }))
            .await
            .assert_forbidden();
        app.get(format!("{base}/packages/htop/removal"))
            .acting_as(user)
            .await
            .assert_forbidden();
    }
    app.get(format!("{base}/package-runs"))
        .acting_as(&member)
        .await
        .assert_ok();
    queue.assert_nothing_pushed();
    assert!(!is_leased(&server).await?);
    Ok(())
}

#[laravel::test]
async fn a_run_has_its_own_unit_and_is_followed_to_its_end(app: Application) -> laravel::Result<()> {
    let queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let run = request(&app, &owner, &server, json!({ "operation": "upgrade_all" })).await?;
    queue.assert_pushed_times::<RunPackageOperation>(1);
    assert!(is_leased(&server).await?, "held from the moment it is accepted");

    let (finished, scripts) = work(&server, UBUNTU, run.id).await;

    assert_eq!(finished.status, PackageRunStatus::Succeeded);
    assert_eq!(finished.exit_code, Some(0));
    let started = sent(&scripts, "systemd-run");
    assert_eq!(started.len(), 1);
    for part in [
        format!("--unit={}", finished.unit),
        "--remain-after-exit".into(),
        "--setenv=DEBIAN_FRONTEND=noninteractive".into(),
        "DPkg::Lock::Timeout=300".into(),
        "upgrade -y".into(),
        "--setenv=PYTHONUNBUFFERED=1".into(),
        "-- apt-get".into(),
    ] {
        assert!(started[0].contains(&part), "{part} in {}", started[0]);
    }
    assert!(
        !scripts.iter().any(|script| script.contains("stdbuf")),
        "its LD_PRELOAD leaks into dpkg's hooks: {scripts:?}"
    );
    let log = app::services::log_files::read(finished.log_path.as_deref()).await;
    assert!(log.ends_with(LOG), "{log}");
    assert!(!is_leased(&server).await?);
    assert_eq!(
        audits().await?,
        [
            (
                "server.packages_upgraded".to_string(),
                Some("upgrade all: requested".to_string())
            ),
            (
                "server.packages_upgraded".to_string(),
                Some("upgrade all: succeeded".to_string())
            ),
        ]
    );

    let (_, again) = work(&server, UBUNTU, run.id).await;
    assert!(again.is_empty(), "a finished run starts nothing");

    let stream = app
        .get(format!("/servers/{}/package-runs/{}/stream", server.id, run.id))
        .acting_as(&owner)
        .await;
    stream
        .assert_ok()
        .assert_see("Reading package lists")
        .assert_see("done");
    Ok(())
}

#[laravel::test]
async fn a_new_worker_reattaches_without_starting_apt_again(app: Application) -> laravel::Result<()> {
    let _queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let mut run = request(&app, &owner, &server, json!({ "operation": "refresh" })).await?;
    update!(run {
        status: PackageRunStatus::Running,
    })
    .await?;

    let (finished, scripts) = work(&server, UBUNTU, run.id).await;

    assert_eq!(finished.status, PackageRunStatus::Succeeded);
    assert!(sent(&scripts, "systemd-run").is_empty());
    Ok(())
}

#[laravel::test]
async fn a_silent_run_gets_a_new_follower(app: Application) -> laravel::Result<()> {
    let queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let run = request(&app, &owner, &server, json!({ "operation": "refresh" })).await?;

    resume_package_runs().await?;
    queue.assert_pushed_times::<RunPackageOperation>(1);
    let long_ago: laravel::time::Timestamp = laravel::now().minus(10.minutes()).into();
    update!(ServerPackageRun::query().filter(ServerPackageRun::id.eq(run.id)) {
        updated_at: long_ago,
    })
    .await?;
    resume_package_runs().await?;
    queue.assert_pushed_times::<RunPackageOperation>(2);
    Ok(())
}

#[laravel::test]
async fn a_failed_unit_fails_the_run(app: Application) -> laravel::Result<()> {
    let _queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let run = request(&app, &owner, &server, json!({ "operation": "upgrade_all" })).await?;
    let host = Host {
        unit: "LoadState=loaded\nActiveState=failed\nSubState=failed\nResult=exit-code\nExecMainStatus=100\n",
        ..UBUNTU
    };

    let (finished, scripts) = work(&server, host, run.id).await;

    assert_eq!(finished.status, PackageRunStatus::Failed);
    assert_eq!(finished.exit_code, Some(100));
    assert_eq!(sent(&scripts, "reset-failed").len(), 1);
    assert!(!is_leased(&server).await?);
    Ok(())
}

#[laravel::test]
async fn one_operation_at_a_time(app: Application) -> laravel::Result<()> {
    let _queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let url = format!("/servers/{}/package-runs", server.id);
    let body = json!({ "operation": "refresh" });

    assert!(server_leases::claim(server.id, "setup", 60).await?);
    app.post(&url)
        .acting_as(&owner)
        .json(body.clone())
        .await
        .assert_status(409);
    assert!(ServerPackageRun::query().first().await?.is_none(), "rolled back");
    server_leases::release(server.id, "setup").await?;

    request(&app, &owner, &server, body.clone()).await?;
    app.post(&url).acting_as(&owner).json(body).await.assert_status(409);
    Ok(())
}

#[laravel::test]
async fn protected_and_malformed_requests_never_reach_the_host(app: Application) -> laravel::Result<()> {
    let queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let url = format!("/servers/{}/package-runs", server.id);

    for name in ["openssh-server", "libc6:amd64", "docker-ce", "openoxide-host"] {
        app.post(&url)
            .acting_as(&owner)
            .json(json!({ "operation": "remove", "packages": [name] }))
            .await
            .assert_status(409);
    }
    for body in [
        json!({ "operation": "install", "packages": ["$(reboot)"] }),
        json!({ "operation": "install", "packages": ["a", "b"] }),
        json!({ "operation": "upgrade_selected" }),
        json!({ "operation": "upgrade_all", "packages": ["htop"] }),
    ] {
        app.post(&url).acting_as(&owner).json(body).await.assert_status(422);
    }
    queue.assert_nothing_pushed();
    assert!(app::models::AgentCommand::query().first().await?.is_none());
    Ok(())
}

#[laravel::test]
async fn the_job_looks_at_the_removal_again(app: Application) -> laravel::Result<()> {
    let _queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let run = request(
        &app,
        &owner,
        &server,
        json!({ "operation": "remove", "packages": ["libfoo"] }),
    )
    .await?;
    let host = Host {
        removes: "Remv libfoo [1.0]\nRemv openssh-server [8.9]\n",
        ..UBUNTU
    };

    let (finished, scripts) = work(&server, host, run.id).await;

    assert_eq!(finished.status, PackageRunStatus::Failed);
    assert!(finished.message.unwrap().contains("openssh-server is protected"));
    assert!(sent(&scripts, "systemd-run").is_empty());
    assert!(!is_leased(&server).await?);
    Ok(())
}

#[laravel::test]
async fn the_preview_lists_what_would_go(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let url = format!("/servers/{}/packages/htop/removal", server.id);

    let (response, scripts) = on_host(&server, UBUNTU, async { app.get(&url).acting_as(&owner).await }).await;

    response.assert_ok().assert_see("\"removes\":[\"htop\"]");
    assert!(sent(&scripts, "systemd-run").is_empty());
    Ok(())
}

#[laravel::test]
async fn unsupported_hosts_are_left_alone(app: Application) -> laravel::Result<()> {
    let _queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;

    for (host, reason) in [
        (
            Host {
                release: "ID=alpine\n",
                ..UBUNTU
            },
            "apt and dnf",
        ),
        (
            Host {
                shells: false,
                ..UBUNTU
            },
            "shell",
        ),
    ] {
        let run = request(&app, &owner, &server, json!({ "operation": "upgrade_all" })).await?;
        let (finished, scripts) = work(&server, host, run.id).await;
        assert_eq!(finished.status, PackageRunStatus::Failed);
        let message = finished.message.unwrap();
        assert!(message.contains(reason), "{message}");
        assert!(sent(&scripts, "systemd-run").is_empty());
    }
    Ok(())
}

#[laravel::test]
async fn updates_name_their_source_and_security_suite(_app: Application) -> laravel::Result<()> {
    let apt = "openssl/jammy-updates,jammy-security 3.0.2 amd64\nvim/jammy-updates 8.2 amd64\n";
    let (_, packages) = parse_updates(UpdateManager::Apt, apt);
    assert_eq!(packages[0].repo.as_deref(), Some("jammy-updates,jammy-security"));
    assert!(packages[0].security);
    assert!(!packages[1].security);
    Ok(())
}
