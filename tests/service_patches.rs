//! Saving patchfiles over HTTP: what is accepted, who may, and where the content must not show up.

use app::models::{AuditLog, PatchOperation, Project, Service, ServiceKind, ServicePatch, User};
use laravel::db::{self, col};
use laravel::model::{create, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const SECRET: &str = "API_TOKEN=patch-super-secret\n";

async fn owner(tag: &str) -> laravel::Result<(User, Project)> {
    let user = create!(User {
        name: "Owner",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "patches",
        slug: format!("patches-{tag}"),
        description: None::<String>,
    })
    .await?;
    Ok((user, project))
}

async fn service(project: &Project, kind: ServiceKind, source: &str, repo: Option<&str>) -> laravel::Result<Service> {
    let mut service = create!(Service {
        project_id: project.id,
        name: format!("svc-{}", uuid::Uuid::new_v4().simple()),
        kind: kind,
        port: 8080,
    })
    .await?;
    update!(service {
        source_type: Some(source),
        repo_url: repo,
    })
    .await?;
    Ok(service)
}

async fn git_app(project: &Project) -> laravel::Result<Service> {
    service(
        project,
        ServiceKind::App,
        "GIT",
        Some("https://git.example.com/acme/web.git"),
    )
    .await
}

fn form(operation: &str, path: &str, content: &str) -> Value {
    json!({ "operation": operation, "file_path": path, "file_text": content })
}

async fn add(app: &Application, user: &User, service: &Service, body: Value) -> TestResponse {
    app.post(&format!("/services/{}/patches", service.id))
        .acting_as(user)
        .json(body)
        .await
}

async fn patches(service: &Service) -> laravel::Result<Vec<ServicePatch>> {
    ServicePatch::query()
        .filter(ServicePatch::service_id.eq(service.id))
        .order_by(ServicePatch::id.asc())
        .get()
        .await
}

#[laravel::test]
async fn a_patch_is_added_read_edited_toggled_and_removed(app: Application) -> laravel::Result<()> {
    let (user, project) = owner("patch-crud").await?;
    let service = git_app(&project).await?;

    add(&app, &user, &service, form("update", "config/app.env", SECRET))
        .await
        .assert_redirect_to(&format!("/services/{}", service.id));
    let patch = patches(&service).await?.remove(0);
    assert_eq!(patch.size, i32::try_from(SECRET.len()).unwrap_or_default());
    assert!(patch.enabled);
    // The trailing newline of a file survives the request.
    assert_eq!(patch.content.as_ref().map(|content| content.as_str()), Some(SECRET));

    let url = format!("/service-patches/{}", patch.id);
    app.get(&url)
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("patch-super-secret");

    app.patch(&url)
        .acting_as(&user)
        .json(form("delete", "config/app.env", "ignored"))
        .await
        .assert_redirect();
    let saved = ServicePatch::find_or_fail(patch.id).await?;
    assert_eq!(saved.operation, PatchOperation::Delete);
    assert_eq!(saved.size, 0);
    assert!(saved.content.is_none());

    app.patch(&format!("{url}/enabled"))
        .acting_as(&user)
        .json(json!({ "enabled": false }))
        .await
        .assert_redirect();
    assert!(!ServicePatch::find_or_fail(patch.id).await?.enabled);

    app.delete(&url).acting_as(&user).await.assert_redirect();
    assert!(patches(&service).await?.is_empty());

    let actions: Vec<String> = AuditLog::query()
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|log| log.action)
        .filter(|action| action.starts_with("service.patch_"))
        .collect();
    assert_eq!(
        actions,
        [
            "service.patch_added",
            "service.patch_updated",
            "service.patch_disabled",
            "service.patch_deleted",
        ]
    );
    Ok(())
}

#[laravel::test]
async fn content_stays_out_of_the_page_the_audit_log_and_the_column(app: Application) -> laravel::Result<()> {
    let (user, project) = owner("patch-secret").await?;
    let service = git_app(&project).await?;
    add(&app, &user, &service, form("create", "app.env", SECRET))
        .await
        .assert_redirect();
    let patch = patches(&service).await?.remove(0);
    app.patch(&format!("/service-patches/{}", patch.id))
        .acting_as(&user)
        .json(form("create", "app.env", "API_TOKEN=patch-other-secret\n"))
        .await
        .assert_redirect();

    app.get(&format!("/services/{}", service.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("app.env")
        .assert_dont_see("patch-super-secret")
        .assert_dont_see("patch-other-secret");

    for log in AuditLog::query().get().await? {
        let row = serde_json::to_string(&log)?;
        assert!(!row.contains("secret\\n") && !row.contains("patch-other"), "{row}");
    }
    let stored: Vec<String> = db::table("service_patches").pluck(col("content")).await?;
    assert_eq!(stored.len(), 1);
    assert!(!stored[0].contains("patch-other-secret"));
    Ok(())
}

#[laravel::test]
async fn bad_paths_duplicates_and_folder_clashes_are_refused(app: Application) -> laravel::Result<()> {
    let (user, project) = owner("patch-paths").await?;
    let service = git_app(&project).await?;
    add(&app, &user, &service, form("update", "config/app.yml", "a: 1"))
        .await
        .assert_redirect();

    for path in [
        "../x",
        "/etc/x",
        ".git/config",
        "config/app.yml",
        "config",
        "config/app.yml/x",
    ] {
        add(&app, &user, &service, form("update", path, "a"))
            .await
            .assert_invalid(&["file_path"]);
    }
    add(&app, &user, &service, form("update", "bin", "a\0b"))
        .await
        .assert_invalid(&["file_text"]);
    assert_eq!(patches(&service).await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn size_and_count_limits_hold(app: Application) -> laravel::Result<()> {
    let (user, project) = owner("patch-limits").await?;
    let service = git_app(&project).await?;
    let largest = "a".repeat(256 * 1024);

    add(&app, &user, &service, form("create", "big", &format!("{largest}a")))
        .await
        .assert_invalid(&["file_text"]);
    for name in ["a", "b", "c", "d"] {
        add(&app, &user, &service, form("create", name, &largest))
            .await
            .assert_redirect();
    }
    add(&app, &user, &service, form("create", "e", "x"))
        .await
        .assert_invalid(&["file_text"]);

    // Re-saving a file does not count its old size against it.
    let first = patches(&service).await?.remove(0);
    app.patch(&format!("/service-patches/{}", first.id))
        .acting_as(&user)
        .json(form("create", "a", &largest))
        .await
        .assert_redirect();
    assert_eq!(patches(&service).await?.len(), 4);

    let crowded = git_app(&project).await?;
    for index in 0..50 {
        create!(ServicePatch {
            service_id: crowded.id,
            operation: PatchOperation::Delete,
            path: format!("file-{index}"),
            enabled: true,
        })
        .await?;
    }
    add(&app, &user, &crowded, form("delete", "one-too-many", ""))
        .await
        .assert_invalid(&["file_path"]);
    Ok(())
}

#[laravel::test]
async fn only_git_built_services_take_patches(app: Application) -> laravel::Result<()> {
    let (user, project) = owner("patch-sources").await?;
    let repo = Some("https://git.example.com/acme/web.git");
    let refused = [
        service(&project, ServiceKind::App, "DOCKER", repo).await?,
        service(&project, ServiceKind::App, "DROP", None).await?,
        service(&project, ServiceKind::App, "GIT", None).await?,
        service(&project, ServiceKind::Compose, "RAW", repo).await?,
        service(&project, ServiceKind::Database, "DOCKER", None).await?,
    ];
    for service in &refused {
        assert!(!service.takes_patches());
        add(&app, &user, service, form("update", "a", "b"))
            .await
            .assert_invalid(&["file_path"]);
    }
    let stack = service(&project, ServiceKind::Compose, "GIT", repo).await?;
    assert!(stack.takes_patches());
    add(
        &app,
        &user,
        &stack,
        form("update", "docker-compose.yml", "services: {}"),
    )
    .await
    .assert_redirect();
    Ok(())
}

#[laravel::test]
async fn another_user_cannot_read_or_change_patches(app: Application) -> laravel::Result<()> {
    let (user, project) = owner("patch-mine").await?;
    let (stranger, _) = owner("patch-stranger").await?;
    let service = git_app(&project).await?;
    add(&app, &user, &service, form("update", "a", SECRET))
        .await
        .assert_redirect();
    let patch = patches(&service).await?.remove(0);
    let url = format!("/service-patches/{}", patch.id);

    add(&app, &stranger, &service, form("update", "b", "x"))
        .await
        .assert_forbidden();
    app.get(&url)
        .acting_as(&stranger)
        .await
        .assert_forbidden()
        .assert_dont_see("patch-super-secret");
    app.patch(&url)
        .acting_as(&stranger)
        .json(form("update", "a", "x"))
        .await
        .assert_forbidden();
    app.patch(&format!("{url}/enabled"))
        .acting_as(&stranger)
        .json(json!({ "enabled": false }))
        .await
        .assert_forbidden();
    app.delete(&url).acting_as(&stranger).await.assert_forbidden();

    let kept = ServicePatch::find_or_fail(patch.id).await?;
    assert!(kept.enabled);
    assert_eq!(kept.content.as_ref().map(|content| content.as_str()), Some(SECRET));
    Ok(())
}
