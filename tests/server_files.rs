//! The file manager end to end: HTTP, policy and audit, down to a real `openoxide-host` working on
//! a scratch directory of this machine.

mod support;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use app::models::{AuditLog, Server, User, Workspace, WorkspaceRole};
use host_runner::service::HostConfig;
use laravel::http::client::Attachment;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{spawn_host, tunnel_listener, wait_until_live};
use tokio::sync::oneshot;

struct Scene {
    owner: User,
    server: Server,
    dir: tempfile::TempDir,
    root: String,
    _power: oneshot::Sender<()>,
}

impl Scene {
    fn path(&self, name: &str) -> PathBuf {
        Path::new(&self.root).join(name)
    }

    fn url(&self, suffix: &str) -> String {
        format!("/servers/{}/files{suffix}", self.server.id)
    }
}

async fn scene() -> laravel::Result<Scene> {
    let owner = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "192.0.2.20",
        agent_token: Some("s3cret"),
    })
    .await?;
    let config = HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    };
    let power = spawn_host(
        tunnel_listener().await,
        format!("{}.s3cret", server.id),
        "edge-1",
        config,
    );
    let server = wait_until_live(server.id).await;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?.to_str().unwrap().to_owned();
    Ok(Scene {
        owner,
        server,
        dir,
        root,
        _power: power,
    })
}

async fn audits() -> laravel::Result<Vec<(String, String)>> {
    Ok(AuditLog::query()
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("server."))
        .map(|log| (log.action, log.metadata.unwrap_or_default()))
        .collect())
}

#[laravel::test]
async fn members_and_outsiders_reach_no_file_endpoint(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut member = User::factory().create().await?;
    let outsider = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "192.0.2.20",
    })
    .await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;
    let base = format!("/servers/{}/files", server.id);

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
            .form([("directory_path", "/tmp")])
            .attach("upload", Attachment::from_data(b"x".to_vec(), "a"))
            .await
            .assert_forbidden();
    }
    assert!(audits().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn critical_and_kernel_paths_are_refused_before_the_host_is_asked(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "192.0.2.20",
    })
    .await?;
    let base = format!("/servers/{}/files", server.id);

    for path in ["/", "/etc", "/var/lib", "/etc/passwd"] {
        app.delete(format!("{base}?file_path={path}"))
            .acting_as(&owner)
            .await
            .assert_forbidden()
            .assert_json_path("code", "protected_path");
    }
    app.put(format!("{base}/content"))
        .acting_as(&owner)
        .json(json!({ "file_path": "/proc/sys/vm/swappiness", "file_text": "1", "expected_sha256": "0" }))
        .await
        .assert_forbidden();
    app.get(format!("{base}?file_path=../etc"))
        .acting_as(&owner)
        .await
        .assert_status(422);
    assert!(audits().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn a_folder_is_listed_folders_first_and_through_a_symlink(app: Application) -> laravel::Result<()> {
    let scene = scene().await?;
    std::fs::write(scene.path("a.txt"), "hello")?;
    std::fs::create_dir(scene.path("zeta"))?;
    symlink("zeta", scene.path("link"))?;

    let listing: Value = app
        .get(scene.url(&format!("?file_path={}", scene.root)))
        .acting_as(&scene.owner)
        .await
        .assert_ok()
        .json();
    let names: Vec<&str> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["link", "zeta", "a.txt"]);
    assert_eq!(listing["entries"][2]["size"], 5);
    assert_eq!(listing["entries"][0]["type"], "symlink");
    assert_eq!(listing["entries"][0]["link_target"], "zeta");

    app.get(scene.url(&format!("?file_path={}/link", scene.root)))
        .acting_as(&scene.owner)
        .await
        .assert_ok()
        .assert_json_path("path", format!("{}/zeta", scene.root));

    Ok(())
}

#[laravel::test]
async fn an_edit_round_trips_exactly_keeps_the_mode_and_is_audited_without_content(
    app: Application,
) -> laravel::Result<()> {
    let scene = scene().await?;
    let file = scene.path("app.conf");
    std::fs::write(&file, "  keep = 1\r\n\n")?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640))?;
    let path = file.to_str().unwrap();
    let content = scene.url(&format!("/content?file_path={path}"));

    let read: Value = app.get(&content).acting_as(&scene.owner).await.assert_ok().json();
    assert_eq!(read["text"], "  keep = 1\r\n\n");
    assert_eq!(read["mode"], "0640");
    let opened = read["sha256"].as_str().unwrap().to_owned();

    let secret = "  token = hunter2\r\n\n";
    app.put(scene.url("/content"))
        .acting_as(&scene.owner)
        .json(json!({ "file_path": path, "file_text": secret, "expected_sha256": opened }))
        .await
        .assert_ok();
    assert_eq!(std::fs::read_to_string(&file)?, secret);
    assert_eq!(std::fs::metadata(&file)?.permissions().mode() & 0o7777, 0o640);

    app.put(scene.url("/content"))
        .acting_as(&scene.owner)
        .json(json!({ "file_path": path, "file_text": "stale", "expected_sha256": opened }))
        .await
        .assert_status(409)
        .assert_json_path("code", "file_changed");
    assert_eq!(std::fs::read_to_string(&file)?, secret);

    let current: Value = app.get(&content).acting_as(&scene.owner).await.json();
    app.put(scene.url("/content"))
        .acting_as(&scene.owner)
        .json(json!({ "file_path": path, "file_text": "", "expected_sha256": current["sha256"] }))
        .await
        .assert_ok();
    assert_eq!(std::fs::read_to_string(&file)?, "");

    let audits = audits().await?;
    assert_eq!(audits.len(), 3, "{audits:?}");
    assert!(audits.iter().all(|(action, _)| action == "server.file_updated"));
    assert!(audits[1].1.contains("failed"));
    assert!(!audits.iter().any(|(_, detail)| detail.contains("hunter2")));

    Ok(())
}

#[laravel::test]
async fn binary_and_oversized_files_are_not_offered_for_editing(app: Application) -> laravel::Result<()> {
    let scene = scene().await?;
    std::fs::write(scene.path("blob"), b"a\0b")?;
    std::fs::write(scene.path("big.log"), "é".repeat(300 * 1024))?;

    app.get(scene.url(&format!("/content?file_path={}/blob", scene.root)))
        .acting_as(&scene.owner)
        .await
        .assert_ok()
        .assert_json_path("binary", true)
        .assert_json_path("sha256", Value::Null);
    let big: Value = app
        .get(scene.url(&format!("/content?file_path={}/big.log", scene.root)))
        .acting_as(&scene.owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(big["truncated"], true);
    assert_eq!(big["binary"], false);
    assert_eq!(big["sha256"], Value::Null);
    assert_eq!(big["size"], 600 * 1024);
    assert_eq!(big["text"].as_str().unwrap().len(), 512 * 1024);

    Ok(())
}

#[laravel::test]
async fn files_are_created_renamed_uploaded_downloaded_and_deleted(app: Application) -> laravel::Result<()> {
    let scene = scene().await?;
    let root = scene.root.clone();

    app.post(scene.url("/directories"))
        .acting_as(&scene.owner)
        .json(json!({ "directory_path": root, "file_name": "site" }))
        .await
        .assert_ok();
    app.post(scene.url(""))
        .acting_as(&scene.owner)
        .json(json!({ "directory_path": format!("{root}/site"), "file_name": "draft" }))
        .await
        .assert_ok();
    app.post(scene.url(""))
        .acting_as(&scene.owner)
        .json(json!({ "directory_path": format!("{root}/site"), "file_name": "draft" }))
        .await
        .assert_status(409)
        .assert_json_path("code", "exists");
    app.post(scene.url("/renames"))
        .acting_as(&scene.owner)
        .json(json!({ "file_path": format!("{root}/site/draft"), "new_name": "final" }))
        .await
        .assert_ok()
        .assert_json_path("path", format!("{root}/site/final"));

    // Larger than one chunk, so it travels in several messages.
    let bytes: Vec<u8> = (0..2_500_000u32).map(|i| (i % 251) as u8).collect();
    app.post(scene.url("/uploads"))
        .acting_as(&scene.owner)
        .form([("directory_path", format!("{root}/site"))])
        .attach("upload", Attachment::from_data(bytes.clone(), "data.bin"))
        .await
        .assert_ok();
    assert_eq!(std::fs::read(scene.path("site/data.bin"))?, bytes);
    assert_eq!(std::fs::read_dir(scene.path("site"))?.count(), 2);

    let download = app
        .get(scene.url(&format!("/download?file_path={root}/site/data.bin")))
        .acting_as(&scene.owner)
        .await;
    download.assert_ok().assert_download("data.bin");
    assert_eq!(download.bytes().as_ref(), bytes);

    let svg = "<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
    std::fs::write(scene.path("site/logo.svg"), svg)?;
    let logo = scene.url(&format!("/download?file_path={root}/site/logo.svg"));
    app.get(logo.as_str())
        .acting_as(&scene.owner)
        .await
        .assert_ok()
        .assert_download("logo.svg")
        .assert_header("content-type", "application/octet-stream");
    app.get(format!("{logo}&inline=1"))
        .acting_as(&scene.owner)
        .await
        .assert_ok()
        .assert_header("content-type", "image/svg+xml")
        .assert_header("content-disposition", "inline; filename=\"logo.svg\"")
        .assert_header("x-content-type-options", "nosniff")
        .assert_header("content-security-policy", "sandbox; default-src 'none'");

    let part = app
        .get(format!("{logo}&inline=1"))
        .acting_as(&scene.owner)
        .header("range", "bytes=1-3")
        .await;
    part.assert_status(206)
        .assert_header("content-range", &format!("bytes 1-3/{}", svg.len()));
    assert_eq!(part.bytes().as_ref(), b"svg");

    // A type the browser is never handed stays an attachment.
    app.get(scene.url(&format!("/download?file_path={root}/site/data.bin&inline=1")))
        .acting_as(&scene.owner)
        .await
        .assert_ok()
        .assert_download("data.bin");

    std::fs::File::create(scene.path("site/huge.png"))?.set_len(20 * 1024 * 1024 + 1)?;
    app.get(scene.url(&format!("/download?file_path={root}/site/huge.png&inline=1")))
        .acting_as(&scene.owner)
        .await
        .assert_status(413)
        .assert_json_path("code", "too_large");
    std::fs::remove_file(scene.path("site/huge.png"))?;
    std::fs::remove_file(scene.path("site/logo.svg"))?;

    app.delete(scene.url(&format!("?file_path={root}/site")))
        .acting_as(&scene.owner)
        .await
        .assert_ok();
    assert!(!scene.path("site").exists());
    assert!(scene.dir.path().exists());

    let actions: Vec<String> = audits().await?.into_iter().map(|(action, _)| action).collect();
    assert_eq!(
        actions,
        [
            "server.directory_created",
            "server.file_created",
            "server.file_created",
            "server.file_renamed",
            "server.file_uploaded",
            "server.file_deleted",
        ]
    );

    Ok(())
}
