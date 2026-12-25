use app::jobs::RunWorkflow;
use app::models::{
    AuditChange, AuditLog, DeployMode, Project, Registry, Service, ServiceKind, Tag, User, Workflow, WorkflowRun,
    WorkflowRunStatus, WorkflowTriggerKind,
};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use workflow::{WorkflowGraph, WorkflowTrigger};

const PROXY: [u8; 4] = [10, 0, 0, 1];

fn behind_a_proxy() -> Application {
    app::testing::configure()
        .with_middleware(|middleware, _| {
            middleware.trust_proxies(["10.0.0.0/8"]);
        })
        .create()
}

async fn project(user: &User) -> laravel::Result<Project> {
    create!(Project {
        user_id: user.id,
        name: "shop",
        slug: "shop",
        description: Some("old text"),
    })
    .await
}

async fn registry(user: &User) -> laravel::Result<Registry> {
    create!(Registry {
        user_id: user.id,
        name: "private",
        registry_url: "https://bot:url-secret-1@registry.example.com/v2?token=url-secret-2",
        username: "bot",
        password: "stored-secret",
    })
    .await
}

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

fn withheld(field: &str) -> AuditChange {
    AuditChange::Withheld {
        field: field.to_string(),
    }
}

fn changes(log: &AuditLog) -> Vec<AuditChange> {
    log.changes.as_ref().expect("changes should be recorded").0.clone()
}

/// Everything the event stored, to search for a secret.
fn stored(log: &AuditLog) -> String {
    serde_json::to_string(log).unwrap()
}

#[laravel::test]
async fn an_update_records_old_and_new_values_and_the_client_ip(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let project = project(&user).await?;
    let tag = create!(Tag {
        user_id: user.id,
        name: "prod",
    })
    .await?;
    let form = json!({ "name": "Shop", "description": "new text", "tag_ids": [tag.id] });

    app.patch(format!("/projects/{}", project.id))
        .with_ip([203, 0, 113, 9])
        .acting_as(&user)
        .json(&form)
        .await
        .assert_redirect();
    let log = latest("project.updated").await?;
    assert_eq!(log.ip_address.as_deref(), Some("203.0.113.9"));
    assert_eq!(
        changes(&log),
        [
            recorded("name", "shop", "Shop"),
            recorded("description", "old text", "new text"),
            recorded("tags", json!([]), json!(["prod"])),
        ]
    );
    app.get("/audit-logs")
        .acting_as(&user)
        .await
        .assert_inertia()
        .equals("auditLogs.0.changes.0.old", "shop")
        .equals("auditLogs.0.changes.0.new", "Shop");

    app.patch(format!("/projects/{}", project.id))
        .acting_as(&user)
        .json(&form)
        .await
        .assert_redirect();
    assert_eq!(changes(&latest("project.updated").await?), []);

    Ok(())
}

#[laravel::test]
async fn a_forwarded_address_is_ignored_without_a_trusted_proxy(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/tags")
        .with_ip(PROXY)
        .header("x-forwarded-for", "198.51.100.7")
        .acting_as(&user)
        .form([("name", "prod")])
        .await
        .assert_redirect();
    let log = latest("tag.created").await?;
    assert_eq!(log.ip_address.as_deref(), Some("10.0.0.1"));
    assert_eq!(log.changes, None);

    Ok(())
}

#[laravel::test(app = behind_a_proxy)]
async fn a_forwarded_address_is_used_only_when_it_came_through_the_trusted_proxy(
    app: Application,
) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    for (sender, name, expected) in [
        (PROXY, "through-proxy", "198.51.100.7"),
        ([203, 0, 113, 9], "direct", "203.0.113.9"),
    ] {
        app.post("/tags")
            .with_ip(sender)
            .header("x-forwarded-for", "198.51.100.7")
            .acting_as(&user)
            .form([("name", name)])
            .await
            .assert_redirect();
        assert_eq!(latest("tag.created").await?.ip_address.as_deref(), Some(expected));
    }

    Ok(())
}

#[laravel::test]
async fn a_job_has_no_ip_even_when_a_request_dispatched_it(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let flow = create!(Workflow {
        user_id: user.id,
        name: "nightly",
        trigger: WorkflowTrigger::default(),
        graph: WorkflowGraph::starter(),
        enabled: true,
    })
    .await?;

    // The sync queue runs the job inside the request that dispatched it.
    app.post(format!("/workflows/{}/run", flow.id))
        .with_ip([203, 0, 113, 9])
        .acting_as(&user)
        .await
        .assert_redirect();
    let log = latest("workflow.executed").await?;
    assert_eq!(log.metadata.as_deref(), Some("succeeded"));
    assert_eq!((log.ip_address, log.changes), (None, None));

    let run = create!(WorkflowRun {
        workflow_id: flow.id,
        status: WorkflowRunStatus::Queued,
        trigger_kind: WorkflowTriggerKind::Manual,
    })
    .await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    let second = latest("workflow.executed").await?;
    assert!(second.id > log.id);
    assert_eq!(second.ip_address, None);

    Ok(())
}

#[laravel::test]
async fn a_changed_credential_is_named_but_never_stored(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let registry = registry(&user).await?;
    let url = format!("/registries/{}", registry.id);

    app.patch(&url)
        .acting_as(&user)
        .form([
            ("username", "robot"),
            ("password", "fresh-secret"),
            ("registry_url", "https://bot:url-secret-3@ghcr.io/v2?token=url-secret-4"),
        ])
        .await
        .assert_redirect();
    let log = latest("registry.updated").await?;
    assert_eq!(
        changes(&log),
        [
            recorded("username", "bot", "robot"),
            recorded(
                "registry_url",
                "https://***@registry.example.com/v2?***",
                "https://***@ghcr.io/v2?***"
            ),
            withheld("password"),
        ]
    );
    assert!(!stored(&log).contains("secret"), "{}", stored(&log));

    app.patch(&url)
        .acting_as(&user)
        .form([("registry_url", "https://bot:url-secret-5@ghcr.io/v2?token=url-secret-6")])
        .await
        .assert_redirect();
    assert_eq!(changes(&latest("registry.updated").await?), [withheld("registry_url")]);

    Ok(())
}

#[laravel::test]
async fn service_env_values_commands_and_files_are_withheld(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let service = create!(Service {
        project_id: project(&user).await?.id,
        name: "web",
        kind: ServiceKind::App,
        env_vars_encrypted: Some("API_KEY=old-secret"),
        db_password_encrypted: Some("old-secret"),
        start_command: Some("serve --token old-secret"),
    })
    .await?;

    app.patch(format!("/services/{}", service.id))
        .acting_as(&user)
        .json(json!({
            "name": "api",
            "env_vars": "API_KEY=new-secret",
            "db_password": "new-secret",
            "start_command": "serve --token new-secret",
            "container_labels": "auth=new-secret",
            "repo_url": "https://new-secret@github.com/acme/api",
        }))
        .await
        .assert_redirect();
    let log = latest("service.updated").await?;
    assert_eq!(
        changes(&log),
        [
            recorded("name", "web", "api"),
            recorded("repo_url", Value::Null, "https://***@github.com/acme/api"),
            withheld("env_vars_encrypted"),
            withheld("db_password_encrypted"),
            withheld("start_command"),
            withheld("container_labels"),
        ]
    );
    assert!(!stored(&log).contains("-secret"), "{}", stored(&log));

    Ok(())
}

#[laravel::test]
async fn an_account_password_change_keeps_no_hash(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.patch("/settings/password")
        .acting_as(&user)
        .form([
            ("current_password", "password"),
            ("password", "a-brand-new-one"),
            ("password_confirmation", "a-brand-new-one"),
        ])
        .await
        .assert_redirect();
    assert_eq!(
        changes(&latest("account.password_changed").await?),
        [withheld("password")]
    );

    Ok(())
}

#[laravel::test]
async fn credentials_in_addresses_are_masked_and_git_users_are_not(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let before = create!(Service {
        project_id: project(&user).await?.id,
        name: "web",
        kind: ServiceKind::App,
    })
    .await?;

    for (sent, kept) in [
        ("git@github.com:acme/web.git", "git@github.com:acme/web.git"),
        ("ssh://git@host/acme/web", "ssh://git@host/acme/web"),
        ("https://github.com/acme/web", "https://github.com/acme/web"),
        ("https://ghp_x@github.com/acme/web", "https://***@github.com/acme/web"),
        ("https://u:p/a?s#s@host/x", "https://***@host/x"),
        ("u:p@host/x", "***@host/x"),
        ("https://host/x?key=1#frag", "https://host/x?***"),
    ] {
        let mut after = before.clone();
        after.repo_url = Some(sent.to_string());
        assert_eq!(
            AuditChange::between(&before, &after).await,
            [recorded("repo_url", Value::Null, kept)]
        );
    }

    Ok(())
}

#[laravel::test]
async fn swarm_settings_are_compared_by_section_and_references_by_name(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let registry = registry(&user).await?;
    let mut service = create!(Service {
        project_id: project(&user).await?.id,
        name: "web",
        kind: ServiceKind::App,
        deploy_mode: DeployMode::Swarm,
        registry_id: Some(registry.id),
    })
    .await?;
    let before = service.clone();
    update!(service {
        registry_id: None::<u64>,
        swarm_registry_id: Some(9999),
        swarm_settings: Some(r#"{"pinned_node":"node-1","labels":{"token":"label-secret"}}"#),
    })
    .await?;

    assert_eq!(
        AuditChange::between(&before, &service).await,
        [
            recorded("registry_id", "private", Value::Null),
            recorded("swarm_registry_id", Value::Null, "#9999"),
            recorded("pinned_node", Value::Null, "node-1"),
            withheld("labels"),
        ]
    );

    Ok(())
}
