//! `/api/v1` servers, SSH keys, destinations, registries, Git providers, mounts and backups.

#[path = "support/api_token.rs"]
mod api_token;
#[path = "support/mcp.rs"]
mod support;

use api_token::bearer;
use app::jobs::{RunServiceBackup, SetupServer};
use app::models::{ApiToken, Service, TokenScope, User, Workspace, WorkspaceMember, WorkspaceRole};
use laravel::db::Json;
use laravel::model::create;
use laravel::queue;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{stack, user};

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

    async fn created(&self, path: &str, body: Value) -> Value {
        self.post(path, body).await.assert_status(201).json()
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

fn path(base: &str, body: &Value) -> String {
    let id = body["id"].as_u64().unwrap_or_else(|| panic!("no id in {body}"));
    format!("{base}/{id}")
}

fn assert_absent(body: &Value, secrets: &[&str]) {
    let text = body.to_string();
    for secret in secrets {
        assert!(!text.contains(secret), "`{secret}` leaked in {text}");
    }
}

async fn ssh_key(api: &Client<'_>) -> Value {
    api.created("/api/v1/ssh-keys", json!({ "name": "deploy", "generate": true }))
        .await
}

fn destination_body() -> Value {
    json!({
        "name": "s3",
        "bucket": "dumps",
        "access_key": "AKIAEXAMPLE",
        "secret_access_key": "s3-very-secret",
        "encryption_enabled": true,
        "encryption_key": "passphrase-of-sixteen-plus",
    })
}

#[laravel::test]
async fn ssh_keys_and_servers_live_a_full_cycle(app: Application) -> laravel::Result<()> {
    let queue = queue::fake();
    let (api, _, _) = client(&app, "owner@example.com").await?;

    let key = ssh_key(&api).await;
    assert_absent(&key, &["PRIVATE KEY", "private_key"]);
    let key_path = path("/api/v1/ssh-keys", &key);
    let renamed: Value = api.patch(&key_path, json!({ "name": "ci" })).await.assert_ok().json();
    assert_eq!(renamed["public_key"], key["public_key"]);
    assert_absent(&api.get("/api/v1/ssh-keys").await.assert_ok().json(), &["PRIVATE KEY"]);

    let server = api
        .created(
            "/api/v1/servers",
            json!({ "name": "web-1", "host": "127.0.0.2", "port": 1, "ssh_key_id": key["id"] }),
        )
        .await;
    assert_eq!(server["bootstrap"], "not_requested");
    assert_eq!(server["config"]["username"], "root");
    assert_eq!(server["runtime"]["status"], "pending");
    assert_absent(&server, &["agent_token", "proxy_config"]);
    api.post("/api/v1/servers", json!({ "name": "no key" }))
        .await
        .assert_status(422);

    let server_path = path("/api/v1/servers", &server);
    let patched: Value = api
        .patch(&server_path, json!({ "name": "web-one" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(patched["config"]["name"], "web-one");
    assert_eq!(patched["config"]["host"], "127.0.0.2");
    assert_eq!(patched["config"]["port"], 1);
    api.get("/api/v1/servers")
        .await
        .assert_ok()
        .assert_json_path("results.0.config.name", "web-one");

    let setup = format!("{server_path}/setup");
    api.get(&setup).await.assert_not_found();
    let started: Value = api.post(&setup, json!({})).await.assert_status(202).json();
    assert_eq!(started["status"], "queued");
    let again: Value = api.post(&setup, json!({})).await.assert_status(202).json();
    assert_eq!(again["id"], started["id"]);
    api.get(&setup).await.assert_ok().assert_json_path("status", "queued");
    queue.assert_pushed_times::<SetupServer>(1);

    api.delete(&key_path)
        .await
        .assert_status(409)
        .assert_json_path("code", "ssh_key_used_by_servers");

    api.delete(&server_path).await.assert_successful();
    api.get(&server_path).await.assert_not_found();
    api.delete(&key_path).await.assert_no_content();
    api.get(&key_path).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn destinations_and_registries_never_answer_their_secrets(app: Application) -> laravel::Result<()> {
    let (api, _, _) = client(&app, "owner@example.com").await?;
    let secrets = [
        "s3-very-secret",
        "passphrase-of-sixteen-plus",
        "registry-pass",
        "rotated-pass",
    ];

    let destination = api.created("/api/v1/destinations", destination_body()).await;
    assert_eq!(destination["has_encryption_key"], true);
    assert_absent(&destination, &secrets);
    api.post("/api/v1/destinations", destination_body())
        .await
        .assert_status(422);
    let destination_path = path("/api/v1/destinations", &destination);
    let patched: Value = api
        .patch(&destination_path, json!({ "name": "s3", "region": "eu-west-1" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(patched["bucket"], "dumps");
    assert_eq!(patched["region"], "eu-west-1");
    assert_absent(&patched, &secrets);
    assert_absent(&api.get("/api/v1/destinations").await.json(), &secrets);
    api.delete(&destination_path).await.assert_no_content();
    api.get(&destination_path).await.assert_not_found();

    let registry = api
        .created(
            "/api/v1/registries",
            json!({ "name": "hub", "registry_url": "ghcr.io", "username": "bot", "password": "registry-pass" }),
        )
        .await;
    assert_absent(&registry, &secrets);
    let registry_path = path("/api/v1/registries", &registry);
    let patched: Value = api
        .patch(&registry_path, json!({ "password": "rotated-pass" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(patched["username"], "bot");
    assert_absent(&patched, &secrets);
    assert_absent(&api.get("/api/v1/registries").await.json(), &secrets);
    api.delete(&registry_path).await.assert_no_content();
    api.get(&registry_path).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn git_providers_live_a_full_cycle_without_answering_tokens(app: Application) -> laravel::Result<()> {
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;

    let provider = api
        .created(
            "/api/v1/git-providers",
            json!({
                "name": "lab",
                "provider_type": "gitlab",
                "config_json": json!({ "access_token": "glpat-topsecret" }).to_string(),
            }),
        )
        .await;
    assert_eq!(provider["configured"], true);
    assert_eq!(provider["stored_secrets"], json!(["access_token"]));
    assert_absent(&provider, &["glpat-topsecret"]);
    let provider_path = path("/api/v1/git-providers", &provider);
    let patched: Value = api
        .patch(&provider_path, json!({ "name": "gitlab" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(patched["configured"], true);
    assert_absent(&patched, &["glpat-topsecret"]);
    assert_absent(&api.get("/api/v1/git-providers").await.json(), &["glpat-topsecret"]);

    let stack = stack(&owner, &workspace, "shop").await?;
    let mut service = Service::find_or_fail(stack.service.id).await?;
    let provider_id = provider["id"].as_u64();
    laravel::model::update!(service {
        git_provider_id: provider_id
    })
    .await?;
    api.delete(&provider_path)
        .await
        .assert_status(409)
        .assert_json_path("code", "git_provider_in_use");
    laravel::model::update!(service {
        git_provider_id: None::<u64>
    })
    .await?;
    api.delete(&provider_path).await.assert_no_content();
    api.get(&provider_path).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn mounts_and_backups_live_a_full_cycle(app: Application) -> laravel::Result<()> {
    let queue = queue::fake();
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    let stack = stack(&owner, &workspace, "shop").await?;
    let service = format!("/api/v1/services/{}", stack.service.id);

    let mounts = format!("{service}/mounts");
    let mount = api
        .created(
            &mounts,
            json!({ "mount_type": "file", "source": "app.conf", "target": "/etc/app.conf", "content": "token=abc123" }),
        )
        .await;
    assert_eq!(mount["content"], "token=abc123");
    api.post(&mounts, json!({ "source": "data", "target": "/etc/app.conf" }))
        .await
        .assert_status(422);
    let mount_path = path("/api/v1/mounts", &mount);
    let patched: Value = api
        .patch(&mount_path, json!({ "read_only": true }))
        .await
        .assert_ok()
        .json();
    assert_eq!(patched["content"], "token=abc123");
    assert_eq!(patched["read_only"], true);
    let reader = scoped(&app, &owner, &workspace, &[TokenScope::Read]).await?;
    let hidden: Value = reader.get(&mounts).await.assert_ok().json();
    assert_eq!(hidden["results"][0]["has_content"], true);
    assert_absent(&hidden, &["abc123"]);
    api.delete(&mount_path).await.assert_no_content();
    api.get(&mount_path).await.assert_not_found();

    let destination = api.created("/api/v1/destinations", destination_body()).await;
    let backups = format!("{service}/backups");
    let backup = api
        .created(
            &backups,
            json!({ "name": "nightly", "volume_name": "app_data", "destination_id": destination["id"] }),
        )
        .await;
    let backup_path = path("/api/v1/backups", &backup);
    let patched: Value = api
        .patch(&backup_path, json!({ "keep_latest": 3 }))
        .await
        .assert_ok()
        .json();
    assert_eq!(patched["volume_name"], "app_data");
    assert_eq!(patched["destination_id"], destination["id"]);
    assert_eq!(patched["keep_latest"], 3);
    api.patch(&backup_path, json!({ "keep_latest": 5000 }))
        .await
        .assert_status(422);
    api.patch(&backup_path, json!({ "compose_service": "db" }))
        .await
        .assert_status(422);
    api.get(&backups)
        .await
        .assert_ok()
        .assert_json_path("results.0.name", "nightly");

    let run: Value = api
        .post(&format!("{backup_path}/run"), json!({}))
        .await
        .assert_status(202)
        .json();
    assert_eq!(run["status"], "queued");
    api.post(&format!("{backup_path}/run"), json!({}))
        .await
        .assert_status(409)
        .assert_json_path("code", "backup_run_in_progress");
    queue.assert_pushed_times::<RunServiceBackup>(1);
    api.get(&format!("{backup_path}/runs"))
        .await
        .assert_ok()
        .assert_json_path("results.0.id", run["id"].clone());

    api.delete(&path("/api/v1/destinations", &destination))
        .await
        .assert_status(409)
        .assert_json_path("code", "destination_has_backups");
    api.delete(&backup_path).await.assert_no_content();
    api.get(&backup_path).await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn another_workspaces_ids_are_not_found_even_for_their_owner(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (api, owner, workspace) = client(&app, "owner@example.com").await?;
    let key = ssh_key(&api).await;
    let destination = api.created("/api/v1/destinations", destination_body()).await;
    let registry = api
        .created(
            "/api/v1/registries",
            json!({ "name": "hub", "registry_url": "ghcr.io", "username": "bot", "password": "registry-pass" }),
        )
        .await;
    let provider = api
        .created(
            "/api/v1/git-providers",
            json!({ "name": "lab", "provider_type": "gitlab" }),
        )
        .await;
    let shop = stack(&owner, &workspace, "shop").await?;
    let service = format!("/api/v1/services/{}", shop.service.id);
    let mount = api
        .created(
            &format!("{service}/mounts"),
            json!({ "source": "data", "target": "/data" }),
        )
        .await;
    let backup = api
        .created(
            &format!("{service}/backups"),
            json!({ "name": "nightly", "volume_name": "data", "destination_id": destination["id"] }),
        )
        .await;

    let elsewhere = Workspace::open(&owner, "Other", false).await?;
    let other = scoped(&app, &owner, &elsewhere, &TokenScope::ALL).await?;
    let server = format!("/api/v1/servers/{}", shop.server.id);
    let resources = [
        server.clone(),
        path("/api/v1/ssh-keys", &key),
        path("/api/v1/destinations", &destination),
        path("/api/v1/registries", &registry),
        path("/api/v1/git-providers", &provider),
        path("/api/v1/mounts", &mount),
        path("/api/v1/backups", &backup),
    ];
    for resource in &resources {
        other.get(resource).await.assert_not_found();
        other.delete(resource).await.assert_not_found();
    }
    for read in [
        format!("{server}/setup"),
        format!("{server}/docker/containers"),
        format!("{server}/docker/images"),
        format!("{server}/docker/volumes"),
        format!("{server}/docker/networks"),
        format!("{server}/swarm"),
        format!("{service}/mounts"),
        format!("{service}/backups"),
        format!("{}/runs", path("/api/v1/backups", &backup)),
    ] {
        other.get(&read).await.assert_not_found();
    }
    other
        .post(&format!("{server}/setup"), json!({}))
        .await
        .assert_not_found();
    other
        .post(&format!("{}/run", path("/api/v1/backups", &backup)), json!({}))
        .await
        .assert_not_found();
    // Naming one of them in a body is no way in either.
    other
        .post(
            "/api/v1/servers",
            json!({ "name": "x", "host": "127.0.0.3", "ssh_key_id": key["id"] }),
        )
        .await
        .assert_not_found();
    other
        .post(
            "/api/v1/registries",
            json!({ "name": "x", "registry_url": "ghcr.io", "username": "u", "password": "p", "server_id": shop.server.id }),
        )
        .await
        .assert_not_found();
    let listed: Value = other.get("/api/v1/destinations").await.assert_ok().json();
    assert_eq!(listed["results"], json!([]));

    Ok(())
}

#[laravel::test]
async fn a_token_only_does_what_its_scopes_allow(app: Application) -> laravel::Result<()> {
    let (_, owner, workspace) = client(&app, "owner@example.com").await?;
    let reader = scoped(&app, &owner, &workspace, &[TokenScope::Read]).await?;
    let writer = scoped(&app, &owner, &workspace, &[TokenScope::Read, TokenScope::Write]).await?;

    for list in ["servers", "ssh-keys", "destinations", "registries", "git-providers"] {
        reader.get(&format!("/api/v1/{list}")).await.assert_ok();
        reader
            .post(&format!("/api/v1/{list}"), json!({}))
            .await
            .assert_forbidden()
            .assert_json_path("code", "insufficient_scope");
    }
    let destination = writer.created("/api/v1/destinations", destination_body()).await;
    let destination = path("/api/v1/destinations", &destination);
    writer.delete(&destination).await.assert_forbidden();
    writer.post("/api/v1/backups/1/run", json!({})).await.assert_forbidden();
    reader
        .post("/api/v1/servers/1/setup", json!({}))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn a_member_uses_the_teams_server_but_needs_to_administer_it_for_docker(app: Application) -> laravel::Result<()> {
    let (_, owner, workspace) = client(&app, "owner@example.com").await?;
    let shop = stack(&owner, &workspace, "shop").await?;
    let member = user("member@example.com").await?;
    create!(WorkspaceMember {
        workspace_id: workspace.id,
        user_id: member.id,
        role: WorkspaceRole::Member,
    })
    .await?;
    let theirs = scoped(&app, &member, &workspace, &TokenScope::ALL).await?;
    let server = format!("/api/v1/servers/{}", shop.server.id);

    theirs.get(&server).await.assert_ok();
    theirs
        .get(&format!("{server}/docker/containers"))
        .await
        .assert_forbidden();

    Ok(())
}
