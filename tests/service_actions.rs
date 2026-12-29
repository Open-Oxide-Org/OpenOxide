use std::collections::BTreeMap;

use app::actions::services::{self, NewService, variables};
use app::actions::{backups, domains, mounts, ports, projects};
use app::http::dto::projects::SaveProject;
use app::models::{AuditLog, Project, Service, ServiceDomain, ServiceMount, ServicePort, User, Workspace};
use app::services::deploy::EnvFile;
use app::services::dns::Dns;
use laravel::testing::prelude::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn input<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("valid input")
}

fn new_service(settings: Option<Value>, request_id: Option<&str>) -> NewService {
    NewService {
        definition: input(json!({ "name": "web", "kind": "app", "image": "nginx:1" })),
        settings: settings.map(input),
        request_id: request_id.map(str::to_string),
    }
}

async fn fixture() -> laravel::Result<(User, Project)> {
    let user = User::factory().create().await?;
    let workspace = Workspace::active(&user).await?;
    let form = SaveProject {
        name: "shop".to_string(),
        description: None,
        tag_ids: vec![],
        tag_names: vec![],
    };
    let project = projects::create(&user, &workspace, &form).await?.project;
    Ok((user, project))
}

async fn web_service(user: &User, project: &Project) -> laravel::Result<Service> {
    let service = services::create(user, project, new_service(None, None)).await?;
    Service::query().with(Service::project).find_or_fail(service.id).await
}

async fn audited(action: &str) -> laravel::Result<u64> {
    AuditLog::query().filter(AuditLog::action.eq(action)).count().await
}

#[laravel::test]
async fn one_create_call_sets_every_writable_field(_app: Application) -> laravel::Result<()> {
    let (user, project) = fixture().await?;
    let settings = json!({ "replicas": 3, "healthcheck_path": "/up", "restart_policy": "always", "build_type": null });

    let service = services::create(&user, &project, new_service(Some(settings), None)).await?;

    let stored = Service::find_or_fail(service.id).await?;
    assert_eq!(stored.replicas, 3);
    assert_eq!(stored.healthcheck_path.as_deref(), Some("/up"));
    assert_eq!(stored.restart_policy.as_deref(), Some("always"));
    assert_eq!(stored.build_type.as_deref(), Some("RAILPACK"));
    assert_eq!(audited("service.created").await?, 1);
    assert_eq!(audited("service.updated").await?, 0);
    Ok(())
}

#[laravel::test]
async fn out_of_range_numbers_are_refused_and_leave_nothing_behind(_app: Application) -> laravel::Result<()> {
    let (user, project) = fixture().await?;

    for settings in [json!({ "replicas": 11 }), json!({ "healthcheck_retries": 0 })] {
        let refused = services::create(&user, &project, new_service(Some(settings), None)).await;
        assert!(refused.is_err());
    }
    assert_eq!(Service::query().count().await?, 0);
    assert_eq!(audited("service.created").await?, 0);

    let service = web_service(&user, &project).await?;
    let form = input(json!({ "replicas": 0 }));
    assert!(services::update(&user, service, form).await.is_err());
    assert_eq!(audited("service.updated").await?, 0);
    Ok(())
}

#[laravel::test]
async fn a_repeated_request_id_returns_the_first_service(_app: Application) -> laravel::Result<()> {
    let (user, project) = fixture().await?;

    let first = services::create(&user, &project, new_service(None, Some("tf-1"))).await?;
    let again = services::create(&user, &project, new_service(None, Some("tf-1"))).await?;
    let unkeyed = services::create(&user, &project, new_service(None, None)).await?;

    assert_eq!(first.id, again.id);
    assert_ne!(first.id, unkeyed.id);
    assert_eq!(audited("service.created").await?, 2);

    let mut other = new_service(None, Some("tf-1"));
    other.definition.name = "api".to_string();
    assert!(services::create(&user, &project, other).await.is_err());
    Ok(())
}

#[laravel::test]
async fn concurrent_variable_patches_keep_both_keys(_app: Application) -> laravel::Result<()> {
    let (user, project) = fixture().await?;
    let service = web_service(&user, &project).await?;
    variables::replace(&user, service.id, Some("# keep\nA=1\n")).await?;

    let set = |key: &str| BTreeMap::from([(key.to_string(), Some("2".to_string()))]);
    let (b, c) = (set("B"), set("C"));
    tokio::try_join!(
        variables::patch(&user, service.id, &b),
        variables::patch(&user, service.id, &c),
    )?;

    let text = variables::read(&Service::find_or_fail(service.id).await?);
    assert!(text.starts_with("# keep\n"));
    assert_eq!(EnvFile::parse(&text).pairs().len(), 3);
    assert_eq!(audited("service.variables_updated").await?, 3);

    variables::patch(&user, service.id, &set("B")).await?;
    assert_eq!(audited("service.variables_updated").await?, 3);
    Ok(())
}

#[laravel::test]
async fn domains_ports_and_mounts_validate_and_audit_once(_app: Application) -> laravel::Result<()> {
    let (user, project) = fixture().await?;
    let service = web_service(&user, &project).await?;
    let dns = Dns::at("http://127.0.0.1:1".to_string());

    let out_of_range = input(json!({ "host": "shop.example.com", "port": 70000 }));
    assert!(domains::create(&user, &service, &dns, &out_of_range).await.is_err());
    assert_eq!(ServiceDomain::query().count().await?, 0);

    let form = input(json!({ "host": "shop.example.com", "port": 80 }));
    let saved = domains::create(&user, &service, &dns, &form).await?;
    domains::delete(&user, &service, saved.domain).await?;

    let port = ports::create(
        &user,
        &service,
        &input(json!({ "published_port": 8080, "target_port": 80 })),
    )
    .await?;
    ports::delete(&user, port).await?;

    let mount = input(json!({ "source": "data", "target": "/data" }));
    let mount = mounts::create(&user, &service, &mount).await?;
    mounts::delete(&user, mount).await?;

    for action in [
        "service.domain_added",
        "service.domain_deleted",
        "service.port_added",
        "service.port_deleted",
        "service.mount_added",
        "service.mount_deleted",
    ] {
        assert_eq!(audited(action).await?, 1, "{action}");
    }
    assert_eq!(ServicePort::query().count().await?, 0);
    assert_eq!(ServiceMount::query().count().await?, 0);
    Ok(())
}

#[laravel::test]
async fn backup_rules_and_service_delete_audit_once(_app: Application) -> laravel::Result<()> {
    let (user, project) = fixture().await?;
    let service = web_service(&user, &project).await?;

    let form = input(json!({ "name": "nightly", "volume_name": "data" }));
    let backup = backups::create_rule(&user, &service, &form).await?;
    let backup = backups::set_enabled(&user, backup, false).await?;
    assert!(!backup.enabled);
    backups::delete_rule(&user, backup).await?;

    assert!(services::restart(&user, service.id).await.is_err());
    assert_eq!(audited("service.restarted").await?, 0);

    services::destroy(&user, service, false, services::DeleteMode::HostCleanup)
        .await?
        .expect("deleted");
    for action in [
        "service.backup_created",
        "service.backup_paused",
        "service.backup_deleted",
        "service.deleted",
    ] {
        assert_eq!(audited(action).await?, 1, "{action}");
    }
    Ok(())
}
