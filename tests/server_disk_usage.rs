//! Disk usage end to end: HTTP and policy, down to a real `openoxide-host` scanning a scratch
//! directory of this machine.

mod support;

use std::fs;

use app::models::{Server, ServerTransport, User};
use app::services::server::disk_usage::{DiskUsageError, ScanSlot, cancel};
use host_runner::service::HostConfig;
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::Value;
use support::{panel_listener, spawn_host, wait_until_live};

#[laravel::test]
async fn disk_usage_is_only_for_those_who_administer_the_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "192.0.2.20",
        transport: ServerTransport::Agent,
    })
    .await?;
    let base = format!("/servers/{}", server.id);

    app.get(format!("{base}/disk-mounts"))
        .acting_as(&other)
        .await
        .assert_forbidden();
    app.get(format!("{base}/disk-usage?file_path=/"))
        .acting_as(&other)
        .await
        .assert_forbidden();
    app.delete(format!("{base}/disk-usage"))
        .acting_as(&other)
        .await
        .assert_forbidden();

    for path in ["relative", "/var/../etc", "/proc"] {
        app.get(format!("{base}/disk-usage?file_path={path}"))
            .acting_as(&owner)
            .await
            .assert_status(422);
    }

    Ok(())
}

#[laravel::test]
async fn a_host_reports_its_mounts_and_a_folders_sizes(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "192.0.2.20",
        agent_token: Some("s3cret"),
    })
    .await?;
    // No shells allowed: these are the host's typed calls.
    let _host = spawn_host(panel_listener().await, server.id, "edge-1", HostConfig::default()).await;
    let server = wait_until_live(server.id).await;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    fs::create_dir(root.join("logs"))?;
    fs::write(root.join("logs/app.log"), vec![1u8; 256 * 1024])?;
    fs::write(root.join("note"), b"x")?;

    let mounts: Value = app
        .get(format!("/servers/{}/disk-mounts", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert!(mounts.as_array().unwrap().iter().any(|mount| mount["path"] == "/"));

    let usage: Value = app
        .get(format!(
            "/servers/{}/disk-usage?file_path={}",
            server.id,
            root.display()
        ))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(usage["entries"][0]["name"], "logs");
    assert_eq!(usage["entries"][0]["kind"], "directory");
    assert!(usage["total"].as_u64().unwrap() >= 256 * 1024);

    app.get(format!("/servers/{}/disk-usage?file_path=/no/such/folder", server.id))
        .acting_as(&owner)
        .await
        .assert_status(404);

    Ok(())
}

#[test]
fn a_server_runs_one_scan_at_a_time_and_can_cancel_it() {
    let slot = ScanSlot::claim(u64::MAX).unwrap();
    assert!(matches!(ScanSlot::claim(u64::MAX), Err(DiskUsageError::Busy)));

    cancel(u64::MAX);
    assert!(slot.cancelled());

    drop(slot);
    assert!(!ScanSlot::claim(u64::MAX).unwrap().cancelled());
}
