//! Logs the panel composes are kept on the server they are about, when its agent can take them.

mod support;

#[allow(dead_code)]
#[path = "support/package_host.rs"]
mod package_host;

use std::path::{Path, PathBuf};

use app::models::{Server, User};
use app::services::log_files::{self, ChunkAt, LogKind};
use host_runner::service::HostConfig;
use laravel::testing::prelude::*;
use package_host::live_server;
use support::{panel_listener, spawn_host, wait_until_live};

async fn linked(owner: &User) -> laravel::Result<(Server, support::Host, PathBuf)> {
    let server = live_server(owner).await?;
    let dir = std::env::temp_dir().join(format!("panel-log-{}", laravel::str::random(12)));
    std::fs::create_dir_all(&dir).unwrap();
    let config = HostConfig {
        unit_log_dir: dir.clone(),
        ..Default::default()
    };
    let host = spawn_host(panel_listener().await, server.id, "panel-log", config).await;
    Ok((wait_until_live(server.id).await, host, dir))
}

fn host_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect()
}

#[laravel::test]
async fn a_linked_host_keeps_the_log_and_the_panel_keeps_none(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, _host, dir) = linked(&owner).await?;

    let path = log_files::save(Some(&server), LogKind::Deployment, 41, None, "==> one\n").await?;
    let same = log_files::save(None, LogKind::Deployment, 41, Some(&path), "==> one\n==> two\n").await?;
    log_files::append(&path, "==> three\n").await?;

    let text = "==> one\n==> two\n==> three\n";
    assert_eq!(same, path);
    assert_eq!(host_files(&dir), vec![text.to_string()]);
    assert_eq!(log_files::read(Some(&path)).await, text);
    assert_eq!(
        log_files::read_from(Some(&path), 8).await,
        (text[8..].to_string(), text.len())
    );
    assert_eq!(log_files::chunk(Some(&path), ChunkAt::Tail).await.text, text);
    assert_eq!(log_files::tail(Some(&path), 10).await, "==> three\n");
    assert!(!log_files::resolve("deployments/41.log").unwrap().exists());

    log_files::delete(Some(&path)).await;
    assert_eq!(host_files(&dir), Vec::<String>::new());
    Ok(())
}

#[laravel::test]
async fn a_rewrite_that_changes_earlier_text_replaces_the_hosts_copy(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, _host, dir) = linked(&owner).await?;

    let path = log_files::save(Some(&server), LogKind::Deployment, 42, None, "Deploying\nstep\n").await?;
    log_files::write(&path, "Deployed\nstep\n").await?;

    assert_eq!(host_files(&dir), vec!["Deployed\nstep\n".to_string()]);
    Ok(())
}

#[laravel::test]
async fn a_server_without_a_link_leaves_the_log_on_the_panel(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = live_server(&owner).await?;

    let path = log_files::save(Some(&server), LogKind::ServerSetup, 43, None, "==> panel\n").await?;

    assert_eq!(path, LogKind::ServerSetup.path(43));
    assert_eq!(log_files::read(Some(&path)).await, "==> panel\n");
    Ok(())
}

#[laravel::test]
async fn a_log_whose_host_is_lost_moves_to_the_panel(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, host, _dir) = linked(&owner).await?;
    let path = log_files::save(Some(&server), LogKind::ServerSetup, 44, None, "==> before\n").await?;
    host.power_off();
    support::eventually("the link closed", || async move {
        let server = Server::query().find_or_fail(server.id).await.unwrap();
        !app::services::agent::link::is_linked(&server)
    })
    .await;

    let text = "==> before\n==> after\n";
    let moved = log_files::save(None, LogKind::ServerSetup, 44, Some(&path), text).await?;

    assert_eq!(moved, LogKind::ServerSetup.path(44));
    assert_eq!(log_files::read(Some(&moved)).await, text);
    Ok(())
}
