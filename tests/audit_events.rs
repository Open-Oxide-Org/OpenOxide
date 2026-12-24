use app::models::{
    AuditChange, AuditLog, DnsProvider, DnsRecord, DnsZone, EnvKeyChanges, Environment, Project, Schedule, Server,
    Service, ServiceBackup, User,
};
use app::services::dns::Dns;
use laravel::model::create;
use laravel::storage;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn latest(action: &str) -> laravel::Result<AuditLog> {
    AuditLog::query()
        .filter(AuditLog::action.eq(action))
        .order_by(AuditLog::id.desc())
        .first_or_fail()
        .await
}

fn recorded(field: &str, old: impl Into<Value>, new: impl Into<Value>) -> AuditChange {
    AuditChange::Recorded {
        field: field.to_string(),
        old: old.into(),
        new: new.into(),
    }
}

fn changes(log: &AuditLog) -> Vec<AuditChange> {
    log.changes.as_ref().expect("changes should be recorded").0.clone()
}

fn metadata(log: &AuditLog) -> Value {
    serde_json::from_str(log.metadata.as_deref().expect("metadata should be recorded")).unwrap()
}

async fn server(user: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: user.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await
}

async fn project(user: &User) -> laravel::Result<Project> {
    create!(Project {
        user_id: user.id,
        name: "shop",
        slug: "shop",
    })
    .await
}

async fn service(user: &User) -> laravel::Result<Service> {
    create!(Service {
        project_id: project(user).await?.id,
        server_id: Some(server(user).await?.id),
        name: "web",
    })
    .await
}

#[laravel::test]
async fn an_environment_variable_edit_names_the_keys_and_keeps_no_value(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let environment = create!(Environment {
        project_id: project(&user).await?.id,
        name: "production",
        env_vars_encrypted: Some("KEEP=same-secret\nGONE=old-secret\nTOKEN=old-secret"),
    })
    .await?;
    let url = format!("/environments/{}/variables", environment.id);
    let edited = json!({ "env_vars": "KEEP=\"same-secret\"\nTOKEN=new-secret\nADDED=new-secret" });

    app.patch(&url).acting_as(&user).json(&edited).await.assert_redirect();
    let log = latest("environment.variables_updated").await?;
    assert_eq!(
        metadata(&log),
        json!({ "added": ["ADDED"], "removed": ["GONE"], "changed": ["TOKEN"] })
    );
    let stored = serde_json::to_string(&log).unwrap();
    assert!(!stored.contains("-secret"), "{stored}");

    app.patch(&url).acting_as(&user).json(&edited).await.assert_redirect();
    let log = latest("environment.variables_updated").await?;
    assert_eq!((log.metadata.as_deref(), changes(&log)), (None, Vec::new()));

    Ok(())
}

#[laravel::test]
async fn lines_inside_a_multiline_secret_are_never_taken_for_names(_app: Application) -> laravel::Result<()> {
    let text = |line: &str| {
        format!(
            "PEM=\"-----BEGIN KEY-----\n{line}=\n-----END KEY-----\"\nRAW=-----BEGIN KEY-----\n{line}=\n-----END KEY-----\nQUOTED='first\n{line}=x'\nAFTER=1"
        )
    };

    assert_eq!(
        EnvKeyChanges::between(&text("c2VjcmV0"), &text("b3RoZXI")),
        Some(EnvKeyChanges {
            added: Vec::new(),
            removed: Vec::new(),
            changed: vec!["PEM".to_string(), "QUOTED".to_string(), "RAW".to_string()],
        })
    );

    Ok(())
}

#[laravel::test]
async fn pausing_and_resuming_schedules_and_backup_rules_is_recorded(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let service = service(&user).await?;
    let script = create!(Schedule {
        user_id: user.id,
        name: "nightly",
        cron_expression: "0 3 * * *",
        command: "",
        enabled: true,
    })
    .await?;
    let cron = create!(Schedule {
        user_id: user.id,
        service_id: Some(service.id),
        name: "sweep",
        cron_expression: "0 4 * * *",
        command: "true",
        enabled: true,
    })
    .await?;
    let backup = create!(ServiceBackup {
        service_id: service.id,
        name: "dump",
        volume_name: "data",
        cron_expression: "0 5 * * *",
        enabled: true,
    })
    .await?;

    for (url, action, name) in [
        (format!("/schedules/{}/enabled", script.id), "schedule", "nightly"),
        (
            format!("/services/{}/schedules/{}/enabled", service.id, cron.id),
            "schedule",
            "sweep",
        ),
        (
            format!("/service-backups/{}/enabled", backup.id),
            "service.backup",
            "dump",
        ),
    ] {
        let separator = if action == "schedule" { "." } else { "_" };
        for (enabled, verb) in [(false, "paused"), (true, "resumed")] {
            app.patch(&url)
                .acting_as(&user)
                .json(json!({ "enabled": enabled }))
                .await
                .assert_redirect();
            let log = latest(&format!("{action}{separator}{verb}")).await?;
            assert_eq!(log.resource_name.as_deref(), Some(name));
            assert_eq!(changes(&log), [recorded("enabled", !enabled, enabled)]);
        }
    }

    Ok(())
}

#[laravel::test]
async fn removing_an_uploaded_archive_is_recorded_once(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let user = User::factory().create().await?;
    let service = create!(Service {
        project_id: project(&user).await?.id,
        name: "site",
        drop_archive_path: Some("drops/1/a.zip"),
        drop_archive_name: Some("site.zip"),
        drop_archive_size: Some(12),
    })
    .await?;
    let url = format!("/services/{}/drop", service.id);

    app.delete(&url).acting_as(&user).await.assert_redirect();
    app.delete(&url).acting_as(&user).await.assert_redirect();

    assert_eq!(
        changes(&latest("service.drop_removed").await?),
        [
            recorded("drop_archive_name", "site.zip", Value::Null),
            recorded("drop_archive_size", 12, Value::Null),
        ]
    );
    let events = AuditLog::query()
        .filter(AuditLog::action.eq("service.drop_removed"))
        .count()
        .await?;
    assert_eq!(events, 1);

    Ok(())
}

#[laravel::test]
async fn cleanup_settings_record_what_changed(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let server = server(&user).await?;

    app.put(format!("/servers/{}/cleanup/settings", server.id))
        .acting_as(&user)
        .json(json!({ "enabled": true, "schedule": "0 3 * * *", "targets": ["images"] }))
        .await
        .assert_ok();

    let log = latest("server.cleanup_settings_updated").await?;
    assert_eq!(log.resource_name.as_deref(), Some("node"));
    assert_eq!(
        changes(&log),
        [
            recorded("enabled", false, true),
            recorded(
                "targets",
                json!(["images", "containers", "build_cache", "networks"]),
                json!(["images"])
            ),
        ]
    );

    Ok(())
}

#[laravel::test]
async fn dns_record_changes_are_recorded(app: Application) -> laravel::Result<()> {
    let provider_api = MockServer::start().await;
    app.swap(Dns::at(provider_api.uri()));
    for verb in ["GET", "POST", "PUT", "DELETE"] {
        let result = if verb == "GET" {
            json!([])
        } else {
            json!({ "id": "r1" })
        };
        Mock::given(method(verb))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": true, "result": result })))
            .mount(&provider_api)
            .await;
    }
    let user = User::factory().create().await?;
    let provider = create!(DnsProvider {
        user_id: user.id,
        name: "cf",
        provider_type: "CLOUDFLARE",
        config: r#"{"apiToken":"secret"}"#,
    })
    .await?;
    let zone = create!(DnsZone {
        dns_provider_id: provider.id,
        zone_id: "z1",
        name: "example.com",
    })
    .await?;
    let cached = async |name: &str| {
        create!(DnsRecord {
            dns_zone_id: zone.id,
            provider_record_id: name,
            name: format!("{name}.example.com"),
            record_type: "A",
            content: "1.2.3.4",
            ttl: 1,
        })
        .await
    };

    app.post(format!("/dns-zones/{}/records", zone.id))
        .acting_as(&user)
        .json(json!({ "record_type": "A", "name": "api", "content": "1.2.3.4" }))
        .await
        .assert_redirect();
    let log = latest("dns.record_created").await?;
    assert_eq!(log.resource_name.as_deref(), Some("api.example.com"));
    assert_eq!(metadata(&log)["content"], "1.2.3.4");

    // Every write re-reads the list, which here is empty, so each step caches its own record.
    let record = cached("www").await?;
    app.patch(format!("/dns-records/{}", record.id))
        .acting_as(&user)
        .json(json!({ "record_type": "A", "name": "www", "content": "5.6.7.8" }))
        .await
        .assert_redirect();
    assert_eq!(
        changes(&latest("dns.record_updated").await?),
        [recorded("content", "1.2.3.4", "5.6.7.8")]
    );

    let record = cached("old").await?;
    app.delete(format!("/dns-records/{}", record.id))
        .acting_as(&user)
        .await
        .assert_redirect();
    assert_eq!(
        latest("dns.record_deleted").await?.resource_name.as_deref(),
        Some("old.example.com")
    );

    let record = cached("bulk").await?;
    app.delete(format!("/dns-zones/{}/records", zone.id))
        .acting_as(&user)
        .json(json!({ "ids": [record.id] }))
        .await
        .assert_redirect();
    assert_eq!(
        latest("dns.record_deleted").await?.resource_name.as_deref(),
        Some("bulk.example.com")
    );

    Ok(())
}
