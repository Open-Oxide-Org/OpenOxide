//! Browsing a service's repository: what can be listed and opened, who may, and what a patch
//! records about the file it was written against.

use std::path::{Path, PathBuf};
use std::process::Command;

use app::models::{Project, Service, ServiceKind, ServicePatch, User};
use app::services::deploy::PatchPath;
use app::services::deploy::source_files::{self, SourceError};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::exec::{CommandExecutor, LocalExecutor};
use serde_json::{Value, json};

const BLOB: &str = "1111111111111111111111111111111111111111";

struct Repo(PathBuf);

impl Repo {
    fn new(tag: &str) -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("openoxide-source-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn write(&self, path: &str, content: &[u8]) -> std::io::Result<()> {
        let full = self.0.join(path);
        std::fs::create_dir_all(full.parent().unwrap_or(Path::new("/")))?;
        std::fs::write(full, content)
    }

    fn commit(&self) -> std::io::Result<()> {
        for args in [&["init", "-q"][..], &["add", "-A"], &["commit", "-q", "-m", "one"]] {
            let status = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false", "-C"])
                .arg(&self.0)
                .args(args)
                .status()?;
            assert!(status.success(), "git {args:?}");
        }
        Ok(())
    }

    fn dir(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn local() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

#[tokio::test]
async fn only_committed_regular_files_are_listed_and_opened() -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repo::new("files")?;
    repo.write("config/app file.yml", b"a: 1\r\n")?;
    repo.write("bad\\name", b"x")?;
    std::os::unix::fs::symlink("/etc/passwd", repo.0.join("link"))?;
    repo.commit()?;
    repo.write("config/app file.yml", b"already patched\n")?;
    repo.write("untracked", b"x")?;

    let listing = source_files::list(&local(), &repo.dir())
        .await
        .map_err(|e| format!("{e:?}"))?;
    let paths: Vec<&str> = listing.entries.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, ["config/app file.yml"]);

    let (dir, executor) = (repo.dir(), local());
    let file = async |path: &str| {
        let path = PatchPath::parse(path).map_err(|_| SourceError::Refused("bad path"))?;
        source_files::read(&executor, &dir, &path).await
    };
    let found = file("config/app file.yml").await.map_err(|e| format!("{e:?}"))?;
    assert_eq!(found.content, "a: 1\r\n");
    assert_eq!(found.blob, listing.entries[0].blob);
    for missing in ["link", "untracked", "config", "nope"] {
        assert!(
            matches!(file(missing).await, Err(SourceError::Refused(why)) if why.contains("no regular file")),
            "{missing}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn large_and_binary_files_are_not_opened() -> Result<(), Box<dyn std::error::Error>> {
    let repo = Repo::new("limits")?;
    repo.write("largest", &vec![b'a'; 256 * 1024])?;
    repo.write("large", &vec![b'a'; 256 * 1024 + 1])?;
    repo.write("nul", b"a\0b")?;
    repo.write("latin1", b"caf\xe9\n")?;
    repo.commit()?;
    let (dir, executor) = (repo.dir(), local());

    for (name, expected) in [
        ("largest", None),
        ("large", Some("256 KiB")),
        ("nul", Some("UTF-8")),
        ("latin1", Some("UTF-8")),
    ] {
        let path = PatchPath::parse(name)?;
        match (source_files::read(&executor, &dir, &path).await, expected) {
            (Ok(file), None) => assert_eq!(file.size, 256 * 1024),
            (Err(SourceError::Refused(why)), Some(part)) => assert!(why.contains(part), "{name}: {why}"),
            (other, _) => panic!("{name}: {:?}", other.map(|file| file.size)),
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_missing_checkout_is_told_apart_from_other_failures() -> Result<(), Box<dyn std::error::Error>> {
    let empty = Repo::new("empty")?;

    for dir in [format!("{}/never", empty.dir()), empty.dir()] {
        let listed = source_files::list(&local(), &dir).await;
        assert_eq!(listed.err(), Some(SourceError::NotCheckedOut), "{dir}");
    }
    Ok(())
}

async fn owner(tag: &str) -> laravel::Result<(User, Service)> {
    let user = create!(User {
        name: "Owner",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "browse",
        slug: format!("browse-{tag}"),
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        name: "svc",
        kind: ServiceKind::App,
        port: 8080,
    })
    .await?;
    update!(service {
        source_type: Some("GIT"),
        repo_url: Some("https://git.example.com/acme/web.git"),
    })
    .await?;
    Ok((user, service))
}

#[laravel::test]
async fn only_those_who_may_update_the_service_browse_it(app: Application) -> laravel::Result<()> {
    let (_, service) = owner("browse-owner").await?;
    let (stranger, _) = owner("browse-stranger").await?;
    let list = format!("/services/{}/source-files", service.id);
    let content = format!("{list}/content?file_path=README.md");

    for url in [&list, &content] {
        app.get(url).acting_as(&stranger).await.assert_forbidden();
        app.get(url)
            .header("Accept", "application/json")
            .await
            .assert_status(401);
    }
    Ok(())
}

#[laravel::test]
async fn a_service_never_deployed_says_why_there_is_nothing_to_browse(app: Application) -> laravel::Result<()> {
    let (user, service) = owner("browse-new").await?;
    let list = format!("/services/{}/source-files", service.id);

    app.get(&list)
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("unavailable", "Deploy once to browse repository files.")
        .assert_json_path("files", json!([]));
    app.get(&format!("{list}/content?file_path=README.md"))
        .header("Accept", "application/json")
        .acting_as(&user)
        .await
        .assert_invalid(&["file_path"])
        .assert_see("Deploy once");
    Ok(())
}

#[laravel::test]
async fn paths_that_leave_the_checkout_are_refused(app: Application) -> laravel::Result<()> {
    let (user, service) = owner("browse-escape").await?;

    for path in ["..%2Fkeys", "%2Fetc%2Fpasswd", ".git%2Fconfig", "a%2F..%2F..%2Fb", ""] {
        app.get(&format!(
            "/services/{}/source-files/content?file_path={path}",
            service.id
        ))
        .header("Accept", "application/json")
        .acting_as(&user)
        .await
        .assert_invalid(&["file_path"])
        .assert_dont_see("/opt/openoxide");
    }
    Ok(())
}

#[laravel::test]
async fn a_patch_records_the_blob_it_was_written_against(app: Application) -> laravel::Result<()> {
    let (user, service) = owner("browse-blob").await?;
    let body = |operation: &str, blob: Value| json!({ "operation": operation, "file_path": "app.yml", "file_text": "a", "base_blob": blob });

    app.post(&format!("/services/{}/patches", service.id))
        .acting_as(&user)
        .json(body("update", json!("HEAD")))
        .await
        .assert_invalid(&["file_path"]);
    app.post(&format!("/services/{}/patches", service.id))
        .acting_as(&user)
        .json(body("update", json!(BLOB)))
        .await
        .assert_redirect();
    let patch = ServicePatch::query()
        .filter(ServicePatch::service_id.eq(service.id))
        .get()
        .await?
        .remove(0);
    assert_eq!(patch.base_blob.as_deref(), Some(BLOB));

    let url = format!("/service-patches/{}", patch.id);
    app.get(&url).acting_as(&user).await.assert_json_path("base_blob", BLOB);

    let newer = "2".repeat(40);
    for (operation, sent, kept) in [
        ("delete", json!(newer), Some(newer.as_str())),
        ("update", Value::Null, None),
        ("create", json!(BLOB), None),
    ] {
        app.patch(&url)
            .acting_as(&user)
            .json(body(operation, sent))
            .await
            .assert_redirect();
        let saved = ServicePatch::find_or_fail(patch.id).await?;
        assert_eq!(saved.base_blob.as_deref(), kept, "{operation}");
    }
    Ok(())
}
