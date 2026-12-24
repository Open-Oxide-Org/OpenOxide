//! What the MCP tools do, and what they refuse.

#[path = "support/mcp.rs"]
mod support;

use app::jobs::DeployService;
use app::models::{
    AuditLog, Deployment, DeploymentStatus, Environment, McpScope, Service, ServiceStatus, User, Workspace,
};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{ALL, Stack, agent, call, deployment, rpc, stack, token, user};

const TOKEN: &str = "oxo_mcp-test-token";

struct Team {
    owner: User,
    workspace: Workspace,
    stack: Stack,
}

async fn team(scopes: &[McpScope]) -> laravel::Result<Team> {
    let owner = user("owner@example.com").await?;
    let workspace = Workspace::open(&owner, "Team", false).await?;
    let stack = stack(&owner, &workspace, "web").await?;
    token(&owner, &workspace, TOKEN, scopes).await?;
    Ok(Team {
        owner,
        workspace,
        stack,
    })
}

async fn tool_names(app: &Application) -> Vec<String> {
    let listed = rpc(app, TOKEN, "tools/list", json!({})).await.json();
    listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_string())
        .collect()
}

#[laravel::test]
async fn each_scope_reveals_only_its_tools(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let workspace = Workspace::open(&owner, "Team", false).await?;
    let read = [
        "list_servers",
        "list_services",
        "get_service",
        "list_deployments",
        "get_deployment",
    ];
    for (scope, extra) in [
        (McpScope::Read, vec![]),
        (McpScope::Logs, vec!["get_deployment_logs", "get_service_logs"]),
        (
            McpScope::Deploy,
            vec!["deploy_service", "cancel_deployment", "rollback_deployment"],
        ),
        (McpScope::Write, vec!["restart_service"]),
        (McpScope::Dangerous, vec!["stop_service"]),
    ] {
        let mut scopes = vec![McpScope::Read, scope];
        scopes.dedup();
        let record = token(&owner, &workspace, TOKEN, &scopes).await?;
        assert_eq!(tool_names(&app).await, [read.to_vec(), extra].concat(), "{scope:?}");
        record.delete().await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_hidden_tool_is_refused_before_anything_happens(app: Application) -> laravel::Result<()> {
    let team = team(&[McpScope::Read]).await?;
    let queue = queue::fake();

    let response = rpc(
        &app,
        TOKEN,
        "tools/call",
        json!({ "name": "deploy_service", "arguments": { "service_id": team.stack.service.id } }),
    )
    .await;
    response
        .assert_json_path("error.code", -32602)
        .assert_json_path("error.message", "This token does not have the `deploy` scope.");

    queue.assert_pushed_times::<DeployService>(0);
    assert_eq!(
        AuditLog::query()
            .filter(AuditLog::action.eq("mcp.tool_called"))
            .count()
            .await?,
        0
    );

    Ok(())
}

/// Policies pass an owner's rows from any of their workspaces, so only the workspace query stops this.
#[laravel::test]
async fn no_tool_reaches_the_owners_other_workspace(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let elsewhere = Workspace::open(&team.owner, "Elsewhere", false).await?;
    let theirs = stack(&team.owner, &elsewhere, "secret").await?;
    let finished = deployment(&theirs.service, DeploymentStatus::Succeeded).await?;
    deployment(&theirs.service, DeploymentStatus::Succeeded).await?;
    let queued = deployment(&theirs.service, DeploymentStatus::Queued).await?;
    // Where the owner is in the browser must not matter.
    elsewhere.switch_to(&team.owner).await?;
    let queue = queue::fake();

    let (_, servers) = call(&app, TOKEN, "list_servers", json!({})).await;
    assert_eq!(servers["servers"].as_array().map(Vec::len), Some(1));
    assert_eq!(servers["servers"][0]["id"], team.stack.server.id);
    let (_, services) = call(&app, TOKEN, "list_services", json!({})).await;
    assert_eq!(services["results"].as_array().map(Vec::len), Some(1));
    assert_eq!(services["results"][0]["id"], team.stack.service.id);
    let (_, filtered) = call(&app, TOKEN, "list_services", json!({ "server_id": theirs.server.id })).await;
    assert_eq!(filtered["results"], json!([]));
    for arguments in [json!({}), json!({ "service_id": theirs.service.id })] {
        let (_, deployments) = call(&app, TOKEN, "list_deployments", arguments).await;
        assert_eq!(deployments["results"], json!([]));
    }

    let service = json!({ "service_id": theirs.service.id });
    let by_deployment = |id: u64| json!({ "deployment_id": id });
    let (refused, commands) = agent("", async {
        let mut refused = Vec::new();
        for (tool, arguments) in [
            ("get_service", service.clone()),
            ("get_deployment", by_deployment(finished.id)),
            ("get_deployment_logs", by_deployment(finished.id)),
            ("get_service_logs", service.clone()),
            ("deploy_service", service.clone()),
            ("cancel_deployment", by_deployment(queued.id)),
            ("rollback_deployment", by_deployment(finished.id)),
            ("restart_service", service.clone()),
            ("stop_service", service.clone()),
        ] {
            refused.push((tool, call(&app, TOKEN, tool, arguments).await));
        }
        refused
    })
    .await?;

    for (tool, (is_error, body)) in refused {
        assert!(is_error, "{tool}: {body}");
        assert_eq!(body, json!({ "code": "not_found", "message": "Not found" }), "{tool}");
    }
    assert!(commands.is_empty(), "{commands:?}");
    queue.assert_pushed_times::<DeployService>(0);
    assert_eq!(
        Deployment::find_or_fail(queued.id).await?.status,
        DeploymentStatus::Queued
    );
    assert_eq!(
        Service::find_or_fail(theirs.service.id).await?.status,
        ServiceStatus::Idle
    );

    Ok(())
}

#[laravel::test]
async fn deploying_queues_once_per_request_id(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let queue = queue::fake();
    let id = team.stack.service.id;
    let arguments = json!({ "service_id": id, "request_id": "retry-me" });

    let (failed, first) = call(&app, TOKEN, "deploy_service", arguments.clone()).await;
    assert!(!failed, "{first}");
    assert_eq!(first["status"], "queued");
    assert_eq!(first["done"], false);
    let (_, again) = call(&app, TOKEN, "deploy_service", arguments).await;
    assert_eq!(again["id"], first["id"]);
    queue.assert_pushed_times::<DeployService>(1);

    let (failed, busy) = call(&app, TOKEN, "deploy_service", json!({ "service_id": id })).await;
    assert!(failed);
    assert_eq!(busy["code"], "deployment_in_progress");

    let (failed, cancelled) = call(
        &app,
        TOKEN,
        "cancel_deployment",
        json!({ "deployment_id": first["id"] }),
    )
    .await;
    assert!(!failed, "{cancelled}");
    assert_eq!(cancelled["status"], "cancelled");
    let (failed, finished) = call(
        &app,
        TOKEN,
        "cancel_deployment",
        json!({ "deployment_id": first["id"] }),
    )
    .await;
    assert!(failed);
    assert_eq!(finished["code"], "deployment_finished");

    Ok(())
}

#[laravel::test]
async fn rolling_back_takes_an_earlier_successful_deployment(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let earlier = deployment(&team.stack.service, DeploymentStatus::Succeeded).await?;
    let current = deployment(&team.stack.service, DeploymentStatus::Succeeded).await?;
    let queue = queue::fake();

    let (failed, refused) = call(
        &app,
        TOKEN,
        "rollback_deployment",
        json!({ "deployment_id": current.id }),
    )
    .await;
    assert!(failed);
    assert_eq!(refused["code"], "rollback_unavailable");
    let (failed, rollback) = call(
        &app,
        TOKEN,
        "rollback_deployment",
        json!({ "deployment_id": earlier.id }),
    )
    .await;
    assert!(!failed, "{rollback}");
    assert_eq!(rollback["rollback_of_id"], earlier.id);
    queue.assert_pushed_times::<DeployService>(1);

    Ok(())
}

#[laravel::test]
async fn views_carry_no_secrets_compose_text_or_logs(app: Application) -> laravel::Result<()> {
    let team = team(&[McpScope::Read]).await?;
    let mut service = team.stack.service.clone();
    update!(service {
        env_vars_encrypted: Some("API_TOKEN=s3cr3t-value"),
        compose_yaml: Some("services: {}"),
        repo_url: Some("https://user:hunter2@example.com/repo.git"),
        build_command: Some("make secret"),
        image: Some("bob:pa55word@registry.example.com/app:1"),
    })
    .await?;
    let mut built = deployment(&service, DeploymentStatus::Succeeded).await?;
    let path = LogKind::Deployment.path(built.id);
    log_files::write(&path, "log line").await?;
    update!(built {
        log_path: Some(path.as_str()),
    })
    .await?;

    let (failed, view) = call(&app, TOKEN, "get_service", json!({ "service_id": service.id })).await;
    assert!(!failed, "{view}");
    assert_eq!(view["env_names"], json!(["API_TOKEN"]));
    assert_eq!(view["image"], "registry.example.com/app:1");
    assert_eq!(view["project"]["id"], team.stack.project.id);
    let (_, deployed) = call(&app, TOKEN, "get_deployment", json!({ "deployment_id": built.id })).await;

    let text = format!("{view}{deployed}");
    for secret in [
        "s3cr3t-value",
        "services: {}",
        "hunter2",
        "make secret",
        "pa55word",
        "log line",
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    Ok(())
}

#[laravel::test]
async fn deployment_logs_return_the_end_of_the_file(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let mut built = deployment(&team.stack.service, DeploymentStatus::Failed).await?;
    let path = LogKind::Deployment.path(built.id);
    log_files::write(&path, &format!("{}the end", "x".repeat(4000))).await?;
    update!(built {
        log_path: Some(path.as_str()),
    })
    .await?;

    let arguments = json!({ "deployment_id": built.id, "max_bytes": 1024 });
    let (failed, logs) = call(&app, TOKEN, "get_deployment_logs", arguments).await;
    assert!(!failed, "{logs}");
    assert_eq!(logs["truncated"], true);
    assert_eq!(logs["done"], true);
    let text = logs["text"].as_str().expect("text");
    assert_eq!(text.len(), 1024);
    assert!(text.ends_with("the end"));

    Ok(())
}

#[laravel::test]
async fn container_logs_are_masked(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    create!(Environment {
        project_id: team.stack.project.id,
        name: "production",
        env_vars_encrypted: Some("SHARED_SECRET=shared-s3cr3t"),
    })
    .await?;
    let mut service = team.stack.service.clone();
    update!(service {
        env_vars_encrypted: Some("API_TOKEN=local-t0ken-value"),
        db_password_encrypted: Some("db-p4ssword"),
    })
    .await?;

    let (result, commands) = agent(
        "booted with local-t0ken-value, shared-s3cr3t and db-p4ssword",
        call(&app, TOKEN, "get_service_logs", json!({ "service_id": service.id })),
    )
    .await?;
    let (failed, logs) = result;

    assert!(!failed, "{logs}");
    assert!(!commands.is_empty());
    let text = logs["text"].as_str().expect("text");
    assert!(text.contains("booted with ********, ******** and ********"), "{text}");

    Ok(())
}

#[laravel::test]
async fn logs_are_withheld_when_a_secret_cannot_be_resolved(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let mut service = team.stack.service.clone();
    update!(service {
        env_vars_encrypted: Some("API_TOKEN=${{vault.missing.token}}"),
    })
    .await?;

    let (result, _) = agent(
        "leaked-value",
        call(&app, TOKEN, "get_service_logs", json!({ "service_id": service.id })),
    )
    .await?;
    let (failed, body) = result;

    assert!(failed);
    assert_eq!(body["code"], "logs_withheld");
    assert!(!body.to_string().contains("leaked-value"));

    Ok(())
}

#[laravel::test]
async fn restart_and_stop_reach_the_host(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let id = team.stack.service.id;

    for (tool, word, status) in [
        ("restart_service", r#""restart""#, "running"),
        ("stop_service", r#""stop""#, "stopped"),
    ] {
        let (result, commands) = agent("", call(&app, TOKEN, tool, json!({ "service_id": id }))).await?;
        let (failed, body) = result;
        assert!(!failed, "{body}");
        assert_eq!(body, json!({ "service_id": id, "status": status }));
        assert!(commands.iter().any(|command| command.contains(word)), "{commands:?}");
    }

    Ok(())
}

#[laravel::test]
#[ignore = "waits 32 seconds, past the framework's default request timeout"]
async fn a_slow_restart_outlives_the_default_request_timeout(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let arguments = json!({ "service_id": team.stack.service.id });

    let slow = async {
        let request = call(&app, TOKEN, "restart_service", arguments);
        tokio::pin!(request);
        // No host answers for longer than the default timeout.
        tokio::select! {
            _ = &mut request => panic!("answered before any host did"),
            _ = tokio::time::sleep(std::time::Duration::from_secs(32)) => {}
        }
        agent("", request).await
    };
    let ((failed, body), _) = slow.await?;

    assert!(!failed, "{body}");

    Ok(())
}

#[laravel::test]
async fn changing_and_log_tools_are_audited_without_argument_values(app: Application) -> laravel::Result<()> {
    let team = team(&ALL).await?;
    let _queue = queue::fake();
    let id = team.stack.service.id;

    call(&app, TOKEN, "list_services", json!({})).await;
    call(
        &app,
        TOKEN,
        "deploy_service",
        json!({ "service_id": id, "request_id": "do-not-record" }),
    )
    .await;
    call(&app, TOKEN, "deploy_service", json!({ "service_id": 999_999 })).await;
    rpc(
        &app,
        TOKEN,
        "tools/call",
        json!({ "name": "stop_service", "arguments": { "service_id": "do-not-record" } }),
    )
    .await
    .assert_json_path("error.code", -32602);

    let logs = AuditLog::query()
        .filter(AuditLog::action.eq("mcp.tool_called"))
        .order_by(AuditLog::id.asc())
        .get()
        .await?;
    let details: Vec<&str> = logs.iter().filter_map(|log| log.metadata.as_deref()).collect();
    assert_eq!(
        details,
        [
            format!("deploy_service service #{id}: ok").as_str(),
            "deploy_service service #999999: not_found",
            "stop_service: invalid_params",
        ]
    );
    assert!(logs.iter().all(|log| log.resource_name.as_deref() == Some("agent")));
    assert!(logs.iter().all(|log| log.workspace_id == Some(team.workspace.id)));

    Ok(())
}

#[laravel::test]
async fn changes_are_limited_per_token(app: Application) -> laravel::Result<()> {
    team(&ALL).await?;
    let arguments = json!({ "service_id": 999_999 });

    for _ in 0..20 {
        let (_, body) = call(&app, TOKEN, "stop_service", arguments.clone()).await;
        assert_eq!(body["code"], "not_found");
    }
    let (failed, body) = call(&app, TOKEN, "stop_service", arguments).await;
    assert!(failed);
    assert_eq!(body["code"], "rate_limited");
    let (failed, _) = call(&app, TOKEN, "list_services", json!({})).await;
    assert!(!failed);

    Ok(())
}

#[laravel::test]
async fn every_schema_property_is_accepted_and_nothing_else(app: Application) -> laravel::Result<()> {
    team(&ALL).await?;
    let listed = rpc(&app, TOKEN, "tools/list", json!({})).await.json();

    for tool in listed["result"]["tools"].as_array().expect("tools") {
        let name = tool["name"].as_str().expect("name");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["additionalProperties"], false, "{name}");
        let mut arguments = serde_json::Map::new();
        for (property, rule) in schema["properties"].as_object().expect("properties") {
            let value = match rule["type"].as_str() {
                Some("integer") => json!(rule["default"].as_u64().unwrap_or(999_999)),
                _ => rule["enum"].get(0).cloned().unwrap_or_else(|| match property.as_str() {
                    "page_token" => Value::Null,
                    _ => json!("web"),
                }),
            };
            arguments.insert(property.clone(), value);
        }
        let send = |arguments: Value| {
            rpc(
                &app,
                TOKEN,
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
        };

        let accepted = send(Value::Object(arguments.clone())).await.json();
        assert!(accepted.get("error").is_none(), "{name}: {accepted}");

        arguments.insert("unexpected".into(), json!(1));
        send(Value::Object(arguments))
            .await
            .assert_json_path("error.code", -32602);
    }

    Ok(())
}
