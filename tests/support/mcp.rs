//! Fixtures and JSON-RPC helpers shared by the MCP tests.
#![allow(dead_code)]

use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, ApiToken, Deployment, DeploymentStatus, Project, Server, Service,
    TokenKind, TokenScope, User, Workspace,
};
use app::services::log_files::{self, LogKind};
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

pub const ALL: [TokenScope; 5] = [
    TokenScope::Read,
    TokenScope::Logs,
    TokenScope::Deploy,
    TokenScope::Write,
    TokenScope::Dangerous,
];

pub async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Mcp User",
        email: email,
        password: "password123",
    })
    .await
}

pub async fn token(
    owner: &User,
    workspace: &Workspace,
    plaintext: &str,
    scopes: &[TokenScope],
) -> laravel::Result<ApiToken> {
    create!(ApiToken {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "agent",
        prefix: &plaintext[..8],
        token_hash: ApiToken::hash(plaintext),
        kind: TokenKind::Mcp,
        scopes: Some(Json(scopes.to_vec())),
    })
    .await
}

pub struct Stack {
    pub server: Server,
    pub project: Project,
    pub service: Service,
}

/// A service on a server that looks connected, both in `workspace`.
pub async fn stack(owner: &User, workspace: &Workspace, name: &str) -> laravel::Result<Stack> {
    let mut server = create!(Server {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: name,
        host: "10.0.0.2",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: name,
        slug: name,
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: name,
        branch: "main",
    })
    .await?;
    let service = Service::find_or_fail(service.id).await?;

    Ok(Stack {
        server,
        project,
        service,
    })
}

pub async fn deployment(service: &Service, status: DeploymentStatus) -> laravel::Result<Deployment> {
    let deployment = create!(Deployment {
        service_id: service.id,
        status: status,
        rollbackable: status == DeploymentStatus::Succeeded,
    })
    .await?;
    Deployment::find_or_fail(deployment.id).await
}

/// One legacy request, as the client that sent `initialize` would make it.
pub async fn rpc(app: &Application, token: &str, method: &str, params: Value) -> TestResponse {
    app.post("/mcp")
        .header("authorization", format!("Bearer {token}"))
        .header("accept", "application/json, text/event-stream")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
        .await
}

/// The result of a `tools/call`: whether it failed, and its decoded text.
pub async fn call(app: &Application, token: &str, tool: &str, arguments: Value) -> (bool, Value) {
    let response = rpc(
        app,
        token,
        "tools/call",
        json!({ "name": tool, "arguments": arguments }),
    )
    .await;
    let body = response.assert_ok().json();
    let result = &body["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool} returned no result: {body}"));
    (
        result["isError"].as_bool().unwrap_or_default(),
        serde_json::from_str(text).expect("tool text is JSON"),
    )
}

/// Stands in for the agent until `work` is done, answering every command with `output`.
pub async fn agent<T>(output: &'static str, work: impl Future<Output = T>) -> laravel::Result<(T, Vec<String>)> {
    let answer = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, output).await?;
                update!(command {
                    status: AgentCommandStatus::Succeeded,
                    exit_code: Some(0),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    let result = tokio::select! {
        result = work => result,
        stopped = answer => {
            stopped?;
            unreachable!()
        }
    };
    let commands = AgentCommand::query().order_by(AgentCommand::id.asc()).get().await?;
    Ok((
        result,
        commands
            .into_iter()
            .map(|command| command.payload.into_inner())
            .collect(),
    ))
}
