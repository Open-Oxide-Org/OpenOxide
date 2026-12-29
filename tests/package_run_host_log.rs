//! A package run's output stays on its host: streamed and read from there, never copied to the panel.

mod support;

#[allow(dead_code)]
#[path = "support/package_host.rs"]
mod package_host;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use app::jobs::RunPackageOperation;
use app::models::{PackageOperation, PackageRunStatus, Server, ServerPackageRun, User};
use app::services::log_files::{self, LogKind, TAIL_BYTES};
use app::services::log_watch;
use host_runner::service::HostConfig;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use package_host::{UBUNTU, live_server, on_host, sent};
use serde_json::{Value, json};
use support::{panel_listener, spawn_host, wait_until_live};

const NOTE: &str = "$ apt-get upgrade -y\n";

/// A server whose real host reads unit logs from the returned directory.
async fn linked(owner: &User) -> laravel::Result<(Server, support::Host, PathBuf)> {
    let server = live_server(owner).await?;
    let dir = std::env::temp_dir().join(format!("host-log-{}", laravel::str::random(12)));
    std::fs::create_dir_all(&dir).unwrap();
    let config = HostConfig {
        unit_log_dir: dir.clone(),
        ..Default::default()
    };
    let host = spawn_host(panel_listener().await, server.id, "pkg-log", config).await;
    Ok((wait_until_live(server.id).await, host, dir))
}

/// A run as `start` leaves it: its command noted on the panel, its output on the host.
async fn host_run(owner: &User, server: &Server, status: PackageRunStatus) -> laravel::Result<ServerPackageRun> {
    let unit = format!("openoxide-pkg-{}", laravel::str::random(16));
    let mut run = create!(ServerPackageRun {
        server_id: server.id,
        user_id: owner.id,
        operation: PackageOperation::UpgradeAll,
        packages: laravel::db::Json(Vec::new()),
        unit: unit.as_str(),
        log_on_host: true,
    })
    .await?;
    let path = LogKind::PackageRun.path(run.id);
    log_files::write(&path, NOTE).await?;
    update!(run {
        status: status,
        log_path: Some(path.as_str()),
    })
    .await?;
    Ok(run)
}

fn write(dir: &Path, run: &ServerPackageRun, text: &str) {
    let path = dir.join(format!("{}.log", run.unit));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// Every panel log file holding `needle`.
fn copies(needle: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, needle: &str, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, needle, found);
            } else if std::fs::read_to_string(&path).is_ok_and(|text| text.contains(needle)) {
                found.push(path);
            }
        }
    }
    let root = log_files::resolve("package-runs").unwrap();
    let mut found = Vec::new();
    walk(root.parent().unwrap(), needle, &mut found);
    found
}

fn stream_url(server: &Server, run: &ServerPackageRun) -> String {
    format!("/servers/{}/package-runs/{}/stream", server.id, run.id)
}

#[laravel::test]
async fn only_a_host_that_can_push_its_log_keeps_it(app: Application) -> laravel::Result<()> {
    let _queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let (live, _host, _dir) = linked(&owner).await?;
    let unlinked = live_server(&owner).await?;

    for (server, kept) in [(live, true), (unlinked, false)] {
        app.post(format!("/servers/{}/package-runs", server.id))
            .acting_as(&owner)
            .json(json!({ "operation": "refresh" }))
            .await
            .assert_status(202);
        let run = ServerPackageRun::query()
            .filter(ServerPackageRun::server_id.eq(server.id))
            .first()
            .await?
            .expect("a run");
        assert_eq!(run.log_on_host, kept);
    }
    Ok(())
}

#[laravel::test]
async fn the_follower_copies_nothing_and_leaves_the_hosts_log(_app: Application) -> laravel::Result<()> {
    let _queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;
    let run = host_run(&owner, &server, PackageRunStatus::Running).await?;

    let (result, scripts) = on_host(&server, UBUNTU, RunPackageOperation { run_id: run.id }.handle()).await;
    result?;

    let finished = ServerPackageRun::query().find_or_fail(run.id).await?;
    assert_eq!(finished.status, PackageRunStatus::Succeeded);
    assert_eq!(finished.host_offset, 0);
    assert_eq!(log_files::read(finished.log_path.as_deref()).await, NOTE);
    assert!(sent(&scripts, "skip=").is_empty(), "{scripts:?}");
    assert!(sent(&scripts, &format!("{}.log", run.unit)).is_empty(), "{scripts:?}");
    Ok(())
}

#[laravel::test]
async fn a_live_page_is_sent_the_hosts_output_as_it_grows(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, _host, dir) = linked(&owner).await?;
    let mut run = host_run(&owner, &server, PackageRunStatus::Running).await?;
    write(&dir, &run, "live-marker one\n");

    let url = stream_url(&server, &run);
    let watching = async { app.get(url).acting_as(&owner).await };
    let working = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        write(&dir, &run, "live-marker caf\u{e9}\n");
        tokio::time::sleep(Duration::from_millis(400)).await;
        write(&dir, &run, "live-marker last\n");
        update!(run {
            status: PackageRunStatus::Succeeded,
        })
        .await
        .unwrap();
        log_watch::touch(&LogKind::PackageRun.path(run.id)).await;
    };
    let (response, ()) = tokio::join!(watching, working);

    let body = response.text();
    response.assert_ok();
    for line in ["apt-get upgrade", "marker one", "marker caf\u{e9}", "marker last"] {
        assert_eq!(body.matches(line).count(), 1, "{line} once in {body}");
    }
    assert!(body.contains("done"), "{body}");
    assert_eq!(copies("live-marker"), Vec::<PathBuf>::new());
    Ok(())
}

#[laravel::test]
async fn history_is_read_from_the_host_from_the_tail_back(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, _host, dir) = linked(&owner).await?;
    let run = host_run(&owner, &server, PackageRunStatus::Succeeded).await?;
    // Several pieces from the host and several chunks for the page.
    let output: String = (0..12_000).map(|n| format!("history-marker {n:06} é\n")).collect();
    write(&dir, &run, &output);
    let size = (NOTE.len() + output.len()) as u64;
    let log = format!("/servers/{}/package-runs/{}/log", server.id, run.id);

    let tail: Value = app.get(&log).acting_as(&owner).await.json();
    assert_eq!(tail["offset"], size);
    let mut start = tail["start"].as_u64().unwrap();
    assert!(size - start <= TAIL_BYTES);
    let mut rebuilt = tail["text"].as_str().unwrap().to_string();
    while start > 0 {
        let older: Value = app.get(format!("{log}?before={start}")).acting_as(&owner).await.json();
        assert_eq!(older["offset"], start);
        rebuilt = older["text"].as_str().unwrap().to_string() + &rebuilt;
        start = older["start"].as_u64().unwrap();
    }
    assert_eq!(rebuilt, format!("{NOTE}{output}"));

    let stream = app.get(stream_url(&server, &run)).acting_as(&owner).await;
    stream
        .assert_ok()
        .assert_see("history-marker 011999")
        .assert_dont_see("history-marker 000000")
        .assert_see("done");
    let resumed = app
        .get(format!("{}?offset={}", stream_url(&server, &run), size - 40))
        .acting_as(&owner)
        .await;
    resumed
        .assert_see("history-marker 011999")
        .assert_dont_see("history-marker 011990");
    assert_eq!(copies("history-marker"), Vec::<PathBuf>::new());
    Ok(())
}

#[laravel::test]
async fn a_short_log_is_sent_whole(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, _host, dir) = linked(&owner).await?;
    let run = host_run(&owner, &server, PackageRunStatus::Failed).await?;
    write(&dir, &run, "E: short\n");
    let log = format!("/servers/{}/package-runs/{}/log", server.id, run.id);

    let chunk: Value = app.get(log).acting_as(&owner).await.json();

    let text = format!("{NOTE}E: short\n");
    assert_eq!(chunk, json!({ "text": text, "start": 0, "offset": text.len() }));
    Ok(())
}
