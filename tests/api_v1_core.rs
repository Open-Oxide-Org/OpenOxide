//! `/api/v1` projects, environments, services, variables, domains, logs and rollbacks.

#[path = "support/api_token.rs"]
mod api_token;
#[path = "support/mcp.rs"]
mod support;

use api_token::bearer;
use app::models::{
    ApiToken, Deployment, DeploymentStatus, Service, ServiceDomain, ServiceStatus, TokenScope, User, Workspace,
};
use app::services::log_files::{self, LogKind};
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{agent, deployment, stack, user};

struct Client<'a> {
    app: &'a Application,
    authorization: String,
}

impl Client<'_> {
    async fn get(&self, path: &str) -> TestResponse {
        self.app
            .get(path)
            .header("accept", "application/json")
            .header("authorization", self.authorization.clone())
            .await
    }

    async fn post(&self, path: &str, body: Value) -> TestResponse {
        self.app
            .post(path)
            .header("accept", "application/json")
            .header("authorization", self.authorization.clone())
            .json(body)
            .await
    }

    async fn put(&self, path: &str, body: Value) -> TestResponse {
        self.app
            .put(path)
            .header("accept", "application/json")
            .header("authorization", self.authorization.clone())
            .json(body)
            .await
    }

    async fn patch(&self, path: &str, body: Value) -> TestResponse {
        self.app
            .patch(path)
            .header("accept", "application/json")
            .header("authorization", self.authorization.clone())
            .json(body)
            .await
    }

    async fn delete(&self, path: &str) -> TestResponse {
        self.app
            .delete(path)
            .header("accept", "application/json")
            .header("authorization", self.authorization.clone())
            .await
    }
}

/// A full-access client for a new user's team workspace.
async fn client<'a>(app: &'a Application, email: &str) -> laravel::Result<(Client<'a>, User, Workspace)> {
    let owner = user(email).await?;
    let workspace = Workspace::open(&owner, "Team", false).await?;
    let authorization = bearer(&owner).await?;

    Ok((Client { app, authorization }, owner, workspace))
}

async fn scoped<'a>(
    app: &'a Application,
    owner: &User,
    workspace: &Workspace,
    scopes: &[TokenScope],
) -> laravel::Result<Client<'a>> {
    let token = format!("oxo_{}", laravel::str::random(40));
    create!(ApiToken {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "scoped",
        prefix: &token[..12],
        token_hash: ApiToken::hash(&token),
        scopes: Some(Json(scopes.to_vec())),
    })
    .await?;

    Ok(Client {
        app,
        authorization: format!("Bearer {token}"),
    })
}

fn id(body: &Value) -> u64 {
    body["id"].as_u64().unwrap_or_else(|| panic!("no id in {body}"))
}

#[laravel::test]
async fn projects_and_environments_live_a_full_cycle(app: Application) -> laravel::Result<()> {
    let (api, _, _) = client(&app, "owner@example.com").await?;

    let project: Value = api
        .post("/api/v1/projects", json!({ "name": "Shop", "tag_names": ["web"] }))
        .await
        .assert_status(201)
        .json();
    let path = format!("/api/v1/projects/{}", id(&project));
    let default_environment = project["default_environment_id"].as_u64().expect("environment");
    api.post("/api/v1/projects", json!({ "name": "Shop" }))
        .await
        .assert_status(422);
    api.get("/api/v1/projects")
        .await
        .assert_ok()
        .assert_json_path("results.0.name", "Shop");

    let patched: Value = api
        .patch(&path, json!({ "description": "Storefront" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(patched["name"], "Shop");
    assert_eq!(patched["tags"][0]["name"], "web");
    assert_eq!(
        patched["tags"][0]["color"].as_str().map(|color| color.starts_with('#')),
        Some(true)
    );
    api.get(&path)
        .await
        .assert_ok()
        .assert_json_path("description", "Storefront");

    let environments = format!("{path}/environments");
    let staging: Value = api
        .post(&environments, json!({ "name": "staging" }))
        .await
        .assert_status(201)
        .json();
    let staging = format!("/api/v1/environments/{}", id(&staging));
    api.post(&environments, json!({ "name": "staging" }))
        .await
        .assert_status(422);
    api.patch(&staging, json!({ "description": "Before production" }))
        .await
        .assert_ok()
        .assert_json_path("name", "staging");
    api.get(&staging)
        .await
        .assert_ok()
        .assert_json_path("description", "Before production");
    api.delete(&staging).await.assert_no_content();
    api.get(&staging).await.assert_not_found();
    api.delete(&format!("/api/v1/environments/{default_environment}"))
        .await
        .assert_status(409)
        .assert_json_path("code", "last_environment");

    api.delete(&path).await.assert_no_content();
    api.get(&path).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn a_service_lives_a_full_cycle_and_refuses_bad_numbers(app: Application) -> laravel::Result<()> {
    let (api, _, _) = client(&app, "owner@example.com").await?;
    let project: Value = api.post("/api/v1/projects", json!({ "name": "Shop" })).await.json();
    let environment = project["default_environment_id"].clone();
    let services = format!("/api/v1/projects/{}/services", id(&project));
    let body = json!({
        "name": "web",
        "kind": "app",
        "environment_id": environment,
        "replicas": 3,
        "healthcheck_path": "/up",
        "request_id": "create-web",
    });

    let created: Value = api.post(&services, body.clone()).await.assert_status(201).json();
    assert_eq!(created["config"]["replicas"], 3);
    assert_eq!(created["config"]["healthcheck_path"], "/up");
    assert_eq!(created["runtime"]["status"], "idle");
    let again: Value = api.post(&services, body).await.assert_status(201).json();
    assert_eq!(id(&again), id(&created));
    api.post(&services, json!({ "name": "big", "kind": "app", "replicas": 50 }))
        .await
        .assert_status(422);
    assert_eq!(Service::query().count().await?, 1);

    let listed: Value = api
        .get(&format!(
            "/api/v1/services?project_id={}&environment_id={environment}&name=web",
            id(&project)
        ))
        .await
        .assert_ok()
        .json();
    assert_eq!(listed["results"].as_array().map(Vec::len), Some(1));
    api.get("/api/v1/services?name=absent")
        .await
        .assert_ok()
        .assert_json_path("results", json!([]));

    let path = format!("/api/v1/services/{}", id(&created));
    api.patch(&path, json!({ "replicas": 0 })).await.assert_status(422);
    api.patch(&path, json!({ "description": "Storefront" }))
        .await
        .assert_ok()
        .assert_json_path("config.description", "Storefront");
    api.patch(&path, json!({ "healthcheck_path": null })).await.assert_ok();
    let shown: Value = api.get(&path).await.assert_ok().json();
    assert_eq!(shown["config"]["healthcheck_path"], Value::Null);
    assert_eq!(shown["config"]["replicas"], 3);

    api.delete(&format!("/api/v1/environments/{environment}"))
        .await
        .assert_status(409);
    api.delete(&format!("/api/v1/projects/{}", id(&project)))
        .await
        .assert_status(409)
        .assert_json_path("code", "project_not_empty");
    api.delete(&path).await.assert_no_content();
    api.get(&path).await.assert_not_found();

    api.post(&services, json!({ "name": "left", "kind": "app" }))
        .await
        .assert_status(201);
    api.delete(&format!("/api/v1/projects/{}?cascade=true", id(&project)))
        .await
        .assert_no_content();
    assert_eq!(Service::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn domains_live_a_full_cycle(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    let stack = stack(&owner, &workspace, "web").await?;
    let domains = format!("/api/v1/services/{}/domains", stack.service.id);

    let domain: Value = api
        .post(
            &domains,
            json!({ "host": "shop.example.com", "port": 8080, "middlewares": ["auth@file"] }),
        )
        .await
        .assert_status(201)
        .json();
    assert_eq!(domain["path"], "/");
    let path = format!("/api/v1/domains/{}", id(&domain));
    api.post(&domains, json!({ "host": "shop.example.com" }))
        .await
        .assert_status(422);
    api.patch(&path, json!({ "port": 70000 })).await.assert_status(422);
    let patched: Value = api.patch(&path, json!({ "https": true })).await.assert_ok().json();
    assert_eq!(patched["port"], 8080);
    assert_eq!(patched["middlewares"], json!(["auth@file"]));
    api.get(&path).await.assert_ok().assert_json_path("https", true);
    api.get(&domains)
        .await
        .assert_ok()
        .assert_json_path("results.0.host", "shop.example.com");
    api.delete(&path).await.assert_no_content();
    api.get(&path).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn values_and_credentials_need_the_secrets_scope(app: Application) -> laravel::Result<()> {
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    let stack = stack(&owner, &workspace, "web").await?;
    let service = format!("/api/v1/services/{}", stack.service.id);
    let project: Value = api.post("/api/v1/projects", json!({ "name": "Shop" })).await.json();
    let environment = format!("/api/v1/environments/{}", project["default_environment_id"]);
    api.patch(
        &service,
        json!({
            "repo_url": "https://bot:repo-token@git.example.com/shop.git",
            "compose_yaml": "services:\n  web:\n    image: nginx # compose-secret\n",
            "db_password": "database-password",
        }),
    )
    .await
    .assert_ok()
    .assert_dont_see("database-password");

    let reader = scoped(&app, &owner, &workspace, &[TokenScope::Read, TokenScope::Write]).await?;
    for variables in [format!("{service}/variables"), format!("{environment}/variables")] {
        // Kept byte for byte: nothing trims a value or turns an empty one into a removal.
        api.put(&variables, json!({ "variables": { "KEY": "  spaced  ", "EMPTY": "" } }))
            .await
            .assert_ok();
        api.get(&variables)
            .await
            .assert_ok()
            .assert_json_path("variables", json!({ "KEY": "  spaced  ", "EMPTY": "" }));

        let hidden: Value = reader.get(&variables).await.assert_ok().json();
        assert_eq!(hidden, json!({ "keys": ["EMPTY", "KEY"] }));
        let written: Value = reader
            .patch(&variables, json!({ "variables": { "EMPTY": null, "OTHER": "value" } }))
            .await
            .assert_ok()
            .json();
        assert_eq!(written, json!({ "keys": ["KEY", "OTHER"] }));
        api.patch(&variables, json!({ "variables": { "not a name": "x" } }))
            .await
            .assert_status(422);
    }

    let hidden = reader.get(&service).await;
    hidden
        .assert_ok()
        .assert_json_path("config.repo_url", "https://git.example.com/shop.git")
        .assert_json_path("config.has_compose_yaml", true)
        .assert_json_path("config.has_env_vars", true)
        .assert_dont_see("repo-token")
        .assert_dont_see("compose-secret")
        .assert_dont_see("database-password")
        .assert_dont_see("spaced");
    reader
        .get("/api/v1/services")
        .await
        .assert_dont_see("repo-token")
        .assert_dont_see("compose-secret");
    api.get(&service)
        .await
        .assert_see("repo-token")
        .assert_see("compose-secret")
        .assert_dont_see("database-password");

    Ok(())
}

#[laravel::test]
async fn concurrent_variable_patches_keep_both_keys(app: Application) -> laravel::Result<()> {
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    let stack = stack(&owner, &workspace, "web").await?;
    let project: Value = api.post("/api/v1/projects", json!({ "name": "Shop" })).await.json();

    for variables in [
        format!("/api/v1/services/{}/variables", stack.service.id),
        format!("/api/v1/environments/{}/variables", project["default_environment_id"]),
    ] {
        let (first, second) = tokio::join!(
            api.patch(&variables, json!({ "variables": { "FIRST": "1" } })),
            api.patch(&variables, json!({ "variables": { "SECOND": "2" } })),
        );
        first.assert_ok();
        second.assert_ok();
        api.get(&variables)
            .await
            .assert_json_path("variables", json!({ "FIRST": "1", "SECOND": "2" }));
    }

    Ok(())
}

#[laravel::test]
async fn another_workspaces_ids_do_not_exist(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    // The same user's other workspace, which the policies alone would let through.
    let elsewhere = Workspace::open(&owner, "Elsewhere", false).await?;
    let other = stack(&owner, &elsewhere, "other").await?;
    workspace.switch_to(&owner).await?;
    let project: Value = api.post("/api/v1/projects", json!({ "name": "Shop" })).await.json();
    let own = stack(&owner, &workspace, "own").await?;

    let environment = create!(app::models::Environment {
        project_id: other.project.id,
        name: "production",
    })
    .await?;
    let domain = create!(ServiceDomain {
        service_id: other.service.id,
        host: "other.example.com",
    })
    .await?;
    let past = deployment(&other.service, DeploymentStatus::Succeeded).await?;

    let project_path = format!("/api/v1/projects/{}", other.project.id);
    let environment_path = format!("/api/v1/environments/{}", environment.id);
    let service_path = format!("/api/v1/services/{}", other.service.id);
    let domain_path = format!("/api/v1/domains/{}", domain.id);
    let deployment_path = format!("/api/v1/deployments/{}", past.id);

    for path in [
        project_path.clone(),
        format!("{project_path}/environments"),
        environment_path.clone(),
        format!("{environment_path}/variables"),
        service_path.clone(),
        format!("{service_path}/variables"),
        format!("{service_path}/logs"),
        format!("{service_path}/domains"),
        domain_path.clone(),
        format!("{deployment_path}/logs"),
    ] {
        api.get(&path).await.assert_not_found();
    }
    for path in [&project_path, &environment_path, &service_path, &domain_path] {
        api.patch(path, json!({})).await.assert_not_found();
        api.delete(path).await.assert_not_found();
    }
    let variables = json!({ "variables": { "A": "1" } });
    for path in [&environment_path, &service_path] {
        api.put(&format!("{path}/variables"), variables.clone())
            .await
            .assert_not_found();
        api.patch(&format!("{path}/variables"), variables.clone())
            .await
            .assert_not_found();
    }
    api.post(&format!("{project_path}/environments"), json!({ "name": "x" }))
        .await
        .assert_not_found();
    api.post(
        &format!("{project_path}/services"),
        json!({ "name": "x", "kind": "app" }),
    )
    .await
    .assert_not_found();
    api.post(&format!("{service_path}/domains"), json!({ "host": "x.example.com" }))
        .await
        .assert_not_found();
    for path in [
        format!("{service_path}/restart"),
        format!("{service_path}/stop"),
        format!("{deployment_path}/rollback"),
    ] {
        api.post(&path, json!({})).await.assert_not_found();
    }

    // A server from there cannot be attached to a service here.
    api.patch(
        &format!("/api/v1/services/{}", own.service.id),
        json!({ "server_id": other.server.id }),
    )
    .await
    .assert_not_found();
    api.post(
        &format!("/api/v1/projects/{}/services", id(&project)),
        json!({ "name": "x", "kind": "app", "server_id": other.server.id }),
    )
    .await
    .assert_not_found();
    api.get(&format!("/api/v1/services?project_id={}", other.project.id))
        .await
        .assert_json_path("results", json!([]));
    api.get("/api/v1/projects").await.assert_dont_see("\"name\":\"other\"");

    Ok(())
}

#[laravel::test]
async fn each_route_names_its_scope(app: Application) -> laravel::Result<()> {
    let (_, owner, workspace) = client(&app, "owner@example.com").await?;
    let reader = scoped(&app, &owner, &workspace, &[TokenScope::Read]).await?;
    let writer = scoped(&app, &owner, &workspace, &[TokenScope::Write]).await?;

    for path in [
        "/api/v1/projects",
        "/api/v1/projects/1/environments",
        "/api/v1/projects/1/services",
        "/api/v1/services/1/domains",
        "/api/v1/services/1/restart",
        "/api/v1/services/1/stop",
        "/api/v1/deployments/1/rollback",
    ] {
        reader
            .post(path, json!({}))
            .await
            .assert_forbidden()
            .assert_json_path("code", "insufficient_scope");
    }
    for path in [
        "/api/v1/projects/1",
        "/api/v1/environments/1",
        "/api/v1/services/1",
        "/api/v1/domains/1",
    ] {
        writer.delete(path).await.assert_forbidden();
        reader.patch(path, json!({})).await.assert_forbidden();
    }
    for path in ["/api/v1/services/1/logs", "/api/v1/deployments/1/logs"] {
        reader.get(path).await.assert_forbidden();
    }
    writer.get("/api/v1/services").await.assert_forbidden();
    writer
        .post("/api/v1/services/1/stop", json!({}))
        .await
        .assert_forbidden();
    reader.get("/api/v1/services").await.assert_ok();

    Ok(())
}

#[laravel::test]
async fn containers_are_operated_and_their_logs_are_masked(app: Application) -> laravel::Result<()> {
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    let stack = stack(&owner, &workspace, "web").await?;
    let service = format!("/api/v1/services/{}", stack.service.id);
    api.put(
        &format!("{service}/variables"),
        json!({ "variables": { "API_TOKEN": "very-secret-value" } }),
    )
    .await
    .assert_ok();

    let (logs, _) = agent("connected with very-secret-value", api.get(&format!("{service}/logs"))).await?;
    logs.assert_ok()
        .assert_see("connected with")
        .assert_dont_see("very-secret-value");

    let (stopped, _) = agent("", api.post(&format!("{service}/stop"), json!({}))).await?;
    stopped.assert_ok().assert_json_path("runtime.status", "stopped");
    let (restarted, _) = agent("", api.post(&format!("{service}/restart"), json!({}))).await?;
    restarted.assert_ok().assert_json_path("runtime.status", "running");
    assert_eq!(
        Service::find_or_fail(stack.service.id).await?.status,
        ServiceStatus::Running
    );

    Ok(())
}

#[laravel::test]
async fn deployment_logs_are_followed_and_rollbacks_queued(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    let stack = stack(&owner, &workspace, "web").await?;
    let mut first: Deployment = deployment(&stack.service, DeploymentStatus::Succeeded).await?;
    let log = LogKind::Deployment.path(first.id);
    log_files::write(&log, "building\n").await?;
    update!(first { log_path: Some(log) }).await?;
    deployment(&stack.service, DeploymentStatus::Succeeded).await?;

    let logs = format!("/api/v1/deployments/{}/logs", first.id);
    api.get(&logs)
        .await
        .assert_ok()
        .assert_json_path("text", "building\n")
        .assert_json_path("offset", 9)
        .assert_json_path("done", true);
    api.get(&format!("{logs}?from=9")).await.assert_json_path("text", "");

    let queued: Value = api
        .post(&format!("/api/v1/deployments/{}/rollback", first.id), json!({}))
        .await
        .assert_status(202)
        .json();
    assert_eq!(queued["status"], "queued");
    api.post(&format!("/api/v1/deployments/{}/rollback", id(&queued)), json!({}))
        .await
        .assert_status(409)
        .assert_json_path("code", "rollback_unavailable");

    Ok(())
}
