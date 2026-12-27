//! The file manager of any container on a server, down to a real `openoxide-host` running
//! `docker exec`. The live cases are skipped where Docker or `alpine` is not at hand.

mod support;

use std::process::Command;

use app::models::{AuditLog, Server, User, Workspace, WorkspaceRole};
use host_runner::service::HostConfig;
use laravel::http::client::Attachment;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{spawn_host, tunnel_listener, wait_until_live};

struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = docker(&["rm", "-f", &self.0]);
    }
}

fn docker(args: &[&str]) -> Option<String> {
    let output = Command::new("docker").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// A container no service of the panel knows about.
fn alpine() -> Option<Container> {
    docker(&["image", "inspect", "alpine:latest"])?;
    let id = docker(&["run", "-d", "alpine:latest", "sleep", "300"]).expect("the container starts");
    Some(Container(id))
}

async fn server_of(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "192.0.2.20",
        agent_token: Some("s3cret"),
    })
    .await
}

#[laravel::test]
async fn members_and_outsiders_reach_no_container_file_endpoint(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut member = User::factory().create().await?;
    let outsider = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    let mut server = server_of(&owner).await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;
    let base = format!("/servers/{}/docker/containers/web/files", server.id);

    for user in [&member, &outsider] {
        app.get(format!("{base}?file_path=/"))
            .acting_as(user)
            .await
            .assert_forbidden();
        app.get(format!("{base}/content?file_path=/etc/hosts"))
            .acting_as(user)
            .await
            .assert_forbidden();
        app.get(format!("{base}/download?file_path=/etc/hosts"))
            .acting_as(user)
            .await
            .assert_forbidden();
        app.put(format!("{base}/content"))
            .acting_as(user)
            .json(json!({ "file_path": "/etc/hosts", "file_text": "x", "expected_sha256": "0" }))
            .await
            .assert_forbidden();
        app.post(base.as_str())
            .acting_as(user)
            .json(json!({ "directory_path": "/tmp", "file_name": "a" }))
            .await
            .assert_forbidden();
        app.post(format!("{base}/directories"))
            .acting_as(user)
            .json(json!({ "directory_path": "/tmp", "file_name": "a" }))
            .await
            .assert_forbidden();
        app.post(format!("{base}/renames"))
            .acting_as(user)
            .json(json!({ "file_path": "/tmp/a", "new_name": "b" }))
            .await
            .assert_forbidden();
        app.delete(format!("{base}?file_path=/tmp/a"))
            .acting_as(user)
            .await
            .assert_forbidden();
        app.post(format!("{base}/uploads"))
            .acting_as(user)
            .attach("upload", Attachment::from_data(b"x".to_vec(), "a.txt"))
            .form([("directory_path", "/tmp")])
            .await
            .assert_forbidden();
    }
    Ok(())
}

#[laravel::test]
async fn an_id_that_reads_as_a_flag_is_refused(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;

    for id in ["-f", "--privileged", "a%20b", "a;id"] {
        let base = format!("/servers/{}/docker/containers/{id}/files", server.id);
        app.get(format!("{base}?file_path=/"))
            .acting_as(&owner)
            .await
            .assert_status(422);
        app.delete(format!("{base}?file_path=/tmp/a"))
            .acting_as(&owner)
            .await
            .assert_status(422);
    }
    Ok(())
}

#[laravel::test]
async fn files_of_any_container_are_managed_and_audited(app: Application) -> laravel::Result<()> {
    let Some(container) = alpine() else {
        eprintln!("skipped: no Docker or no alpine image");
        return Ok(());
    };
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    let config = HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    };
    let _power = spawn_host(
        tunnel_listener().await,
        format!("{}.s3cret", server.id),
        "edge-1",
        config,
    );
    let server = wait_until_live(server.id).await;
    let base = format!("/servers/{}/docker/containers/{}/files", server.id, container.0);

    app.post(base.as_str())
        .acting_as(&owner)
        .json(json!({ "directory_path": "/tmp", "file_name": "app.conf" }))
        .await
        .assert_ok();
    let view: Value = app
        .get(format!("{base}/content?file_path=/tmp/app.conf"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    app.put(format!("{base}/content"))
        .acting_as(&owner)
        .json(json!({ "file_path": "/tmp/app.conf", "file_text": "port=80\n", "expected_sha256": view["sha256"] }))
        .await
        .assert_ok();
    assert_eq!(
        docker(&["exec", &container.0, "cat", "/tmp/app.conf"]).as_deref(),
        Some("port=80")
    );

    app.post(format!("{base}/directories"))
        .acting_as(&owner)
        .json(json!({ "directory_path": "/tmp", "file_name": "logs" }))
        .await
        .assert_ok();
    app.post(format!("{base}/uploads"))
        .acting_as(&owner)
        .attach("upload", Attachment::from_data(b"<svg/>".to_vec(), "logo.svg"))
        .form([("directory_path", "/tmp/logs")])
        .await
        .assert_ok();
    app.get(format!("{base}/download?file_path=/tmp/logs/logo.svg&inline=1"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_header("content-type", "image/svg+xml")
        .assert_header("content-security-policy", "sandbox; default-src 'none'");
    app.post(format!("{base}/renames"))
        .acting_as(&owner)
        .json(json!({ "file_path": "/tmp/logs", "new_name": "old" }))
        .await
        .assert_ok();
    let listing: Value = app
        .get(format!("{base}?file_path=/tmp"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    let names: Vec<&str> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["old", "app.conf"]);
    app.delete(format!("{base}?file_path=/tmp/old"))
        .acting_as(&owner)
        .await
        .assert_ok();

    let audits: Vec<String> = AuditLog::query()
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("server.container_"))
        .map(|log| {
            assert_eq!(log.category, "infrastructure");
            log.action
        })
        .collect();
    assert_eq!(
        audits,
        [
            "server.container_file_created",
            "server.container_file_updated",
            "server.container_directory_created",
            "server.container_file_uploaded",
            "server.container_file_renamed",
            "server.container_file_deleted",
        ]
    );

    app.get(format!(
        "/servers/{}/docker/containers/no-such-container/files",
        server.id
    ))
    .acting_as(&owner)
    .await
    .assert_status(404);

    // No shell, as in a distroless image.
    docker(&["exec", &container.0, "rm", "/bin/sh"]).unwrap();
    let refused: Value = app
        .get(format!("{base}?file_path=/"))
        .acting_as(&owner)
        .await
        .assert_status(422)
        .json();
    assert!(refused.to_string().contains("no shell"), "{refused}");

    docker(&["stop", "-t", "0", &container.0]).unwrap();
    let stopped: Value = app
        .get(format!("{base}?file_path=/"))
        .acting_as(&owner)
        .await
        .assert_status(409)
        .json();
    assert!(stopped.to_string().contains("not running"), "{stopped}");
    Ok(())
}
