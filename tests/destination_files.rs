//! The bucket browser of S3 destinations. The round trips run against the development MinIO
//! (`OPENOXIDE_TEST_MINIO`), in a bucket they create and remove; without it they are skipped.

use std::process::Command;

use app::models::{AuditLog, Destination, User, Workspace, WorkspaceRole};
use laravel::http::client::Attachment;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const CONTAINER: &str = "openoxide-dev-minio-1";
const ENDPOINT: &str = "http://127.0.0.1:19000";
const ACCESS_KEY: &str = "openoxide";
const SECRET_KEY: &str = "openoxide-secret";

fn mc(arguments: &[&str]) -> bool {
    let alias = format!("MC_HOST_t=http://{ACCESS_KEY}:{SECRET_KEY}@127.0.0.1:9000");
    Command::new("docker")
        .args(["exec", "-e", &alias, CONTAINER, "mc"])
        .args(arguments)
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Removed again on drop, also when the test fails.
struct TemporaryBucket(String);

impl TemporaryBucket {
    fn create() -> Option<Self> {
        let name = format!("oo-files-test-{}", uuid::Uuid::new_v4().simple());
        mc(&["mb", &format!("t/{name}")]).then(|| Self(name))
    }
}

impl Drop for TemporaryBucket {
    fn drop(&mut self) {
        mc(&["rb", "--force", &format!("t/{}", self.0)]);
    }
}

async fn destination(owner: &User, bucket: &str) -> laravel::Result<Destination> {
    create!(Destination {
        user_id: owner.id,
        name: "store",
        provider: "minio",
        bucket: bucket,
        region: "us-east-1",
        endpoint: Some(ENDPOINT),
        access_key: ACCESS_KEY,
        secret_access_key: SECRET_KEY,
    })
    .await
}

async fn audits() -> laravel::Result<Vec<String>> {
    Ok(AuditLog::query()
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("destination."))
        .map(|log| log.action)
        .collect())
}

#[laravel::test]
async fn members_and_outsiders_reach_no_bucket_endpoint(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut member = User::factory().create().await?;
    let outsider = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    let mut destination = destination(&owner, "unused").await?;
    update!(destination {
        workspace_id: Some(workspace.id),
    })
    .await?;
    let base = format!("/destinations/{}/files", destination.id);

    for user in [&member, &outsider] {
        for url in ["?file_path=/", "/content?file_path=/a", "/download?file_path=/a"] {
            app.get(format!("{base}{url}")).acting_as(user).await.assert_forbidden();
        }
        app.put(format!("{base}/content"))
            .acting_as(user)
            .json(json!({ "file_path": "/a", "file_text": "x", "expected_sha256": "0" }))
            .await
            .assert_forbidden();
        for url in ["", "/directories"] {
            app.post(format!("{base}{url}"))
                .acting_as(user)
                .json(json!({ "directory_path": "/", "file_name": "a" }))
                .await
                .assert_forbidden();
        }
        app.post(format!("{base}/renames"))
            .acting_as(user)
            .json(json!({ "file_path": "/a", "new_name": "b" }))
            .await
            .assert_forbidden();
        app.delete(format!("{base}?file_path=/a"))
            .acting_as(user)
            .await
            .assert_forbidden();
        app.post(format!("{base}/uploads"))
            .acting_as(user)
            .form([("directory_path", "/")])
            .attach("upload", Attachment::from_data(b"x".to_vec(), "a"))
            .await
            .assert_forbidden();
    }
    assert!(audits().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn the_root_and_unclean_paths_are_refused_before_the_bucket_is_asked(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let destination = destination(&owner, "unused").await?;
    let base = format!("/destinations/{}/files", destination.id);

    for path in ["/", "//"] {
        app.delete(format!("{base}?file_path={path}"))
            .acting_as(&owner)
            .await
            .assert_forbidden()
            .assert_json_path("code", "protected_path");
    }
    app.post(format!("{base}/renames"))
        .acting_as(&owner)
        .json(json!({ "file_path": "/", "new_name": "b" }))
        .await
        .assert_forbidden();
    for path in ["../a", "/a/../b", "/a%5Cb"] {
        app.delete(format!("{base}?file_path={path}"))
            .acting_as(&owner)
            .await
            .assert_status(422);
    }
    app.post(base.as_str())
        .acting_as(&owner)
        .json(json!({ "directory_path": "/", "file_name": "a/b" }))
        .await
        .assert_status(422);
    assert!(audits().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn objects_and_folders_round_trip_through_minio(app: Application) -> laravel::Result<()> {
    let Some(bucket) = TemporaryBucket::create() else {
        eprintln!("skipped: {CONTAINER} is not available");
        return Ok(());
    };
    let owner = User::factory().create().await?;
    let destination = destination(&owner, &bucket.0).await?;
    let base = format!("/destinations/{}/files", destination.id);
    let get = async |url: String| -> Value { app.get(url).acting_as(&owner).await.assert_ok().json() };
    let names = |listing: &Value| -> Vec<String> {
        listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_owned())
            .collect()
    };

    for (directory, name) in [("/", "docs"), ("/docs", "empty")] {
        app.post(format!("{base}/directories"))
            .acting_as(&owner)
            .json(json!({ "directory_path": directory, "file_name": name }))
            .await
            .assert_ok();
    }
    app.post(format!("{base}/uploads"))
        .acting_as(&owner)
        .form([("directory_path", "/docs")])
        .attach("upload", Attachment::from_data(b"hello".to_vec(), "a.txt"))
        .await
        .assert_ok()
        .assert_json_path("path", "/docs/a.txt");
    app.post(base.as_str())
        .acting_as(&owner)
        .json(json!({ "directory_path": "/docs", "file_name": "a.txt" }))
        .await
        .assert_status(409)
        .assert_json_path("code", "exists");

    let listing = get(format!("{base}?file_path=/docs")).await;
    assert_eq!(names(&listing), ["empty", "a.txt"]);
    assert_eq!(listing["entries"][0]["type"], "directory");
    assert_eq!(listing["entries"][1]["size"], 5);
    assert!(listing["entries"][1]["modified"].as_i64().unwrap() > 0);

    let view = get(format!("{base}/content?file_path=/docs/a.txt")).await;
    assert_eq!(view["text"], "hello");
    let save = json!({ "file_path": "/docs/a.txt", "file_text": " edited\n", "expected_sha256": view["sha256"] });
    app.put(format!("{base}/content"))
        .acting_as(&owner)
        .json(save.clone())
        .await
        .assert_ok();
    app.put(format!("{base}/content"))
        .acting_as(&owner)
        .json(save)
        .await
        .assert_status(409)
        .assert_json_path("code", "file_changed");
    app.get(format!("{base}/download?file_path=/docs/a.txt"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_see(" edited\n");

    app.post(format!("{base}/uploads"))
        .acting_as(&owner)
        .form([("directory_path", "/")])
        .attach("upload", Attachment::from_data(b"<svg/>".to_vec(), "logo.svg"))
        .await
        .assert_ok();
    let logo = format!("{base}/download?file_path=/logo.svg");
    app.get(logo.as_str())
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_download("logo.svg");
    app.get(format!("{logo}&inline=1"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_header("content-type", "image/svg+xml")
        .assert_header("content-disposition", "inline; filename=\"logo.svg\"")
        .assert_header("x-content-type-options", "nosniff")
        .assert_header("content-security-policy", "sandbox; default-src 'none'");
    let part = app
        .get(format!("{logo}&inline=1"))
        .acting_as(&owner)
        .header("range", "bytes=1-3")
        .await;
    part.assert_status(206).assert_header("content-range", "bytes 1-3/6");
    assert_eq!(part.bytes().as_ref(), b"svg");
    app.delete(format!("{base}?file_path=/logo.svg"))
        .acting_as(&owner)
        .await
        .assert_ok();

    app.post(format!("{base}/uploads"))
        .acting_as(&owner)
        .form([("directory_path", "/docs")])
        .attach("upload", Attachment::from_data(vec![0, 1, 2], "blob.bin"))
        .await
        .assert_ok();
    let binary = get(format!("{base}/content?file_path=/docs/blob.bin")).await;
    assert_eq!(binary["binary"], true);
    assert_eq!(binary["text"], Value::Null);

    app.post(format!("{base}/renames"))
        .acting_as(&owner)
        .json(json!({ "file_path": "/docs/blob.bin", "new_name": "data.bin" }))
        .await
        .assert_ok()
        .assert_json_path("path", "/docs/data.bin");
    app.post(format!("{base}/renames"))
        .acting_as(&owner)
        .json(json!({ "file_path": "/docs", "new_name": "papers" }))
        .await
        .assert_ok();
    assert_eq!(names(&get(format!("{base}?file_path=/")).await), ["papers"]);
    assert_eq!(
        names(&get(format!("{base}?file_path=/papers")).await),
        ["empty", "a.txt", "data.bin"]
    );

    app.delete(format!("{base}?file_path=/papers/a.txt"))
        .acting_as(&owner)
        .await
        .assert_ok();
    app.delete(format!("{base}?file_path=/papers"))
        .acting_as(&owner)
        .await
        .assert_ok();
    assert!(names(&get(format!("{base}?file_path=/")).await).is_empty());
    app.delete(format!("{base}?file_path=/papers"))
        .acting_as(&owner)
        .await
        .assert_not_found();

    let audits = audits().await?;
    for action in [
        "destination.directory_created",
        "destination.file_uploaded",
        "destination.file_created",
        "destination.file_updated",
        "destination.file_renamed",
        "destination.file_deleted",
    ] {
        assert!(audits.iter().any(|logged| logged == action), "{action} was not audited");
    }

    Ok(())
}
