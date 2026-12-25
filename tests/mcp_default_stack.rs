//! MCP deploys on the stack a Tokio worker gets by default. The stack is set here, so an exported
//! `RUST_MIN_STACK` cannot hide an overflow.

#[path = "support/mcp.rs"]
mod support;

use app::jobs::DeployService;
use app::models::{DeploymentStatus, Workspace};
use laravel::queue;
use laravel::testing::prelude::*;
use serde_json::json;
use support::{ALL, call, deployment, stack, token, user};

const TOKEN: &str = "oxo_mcp-test-token";
const WORKER_STACK: usize = 2 * 1024 * 1024;

#[test]
fn deploy_tools_fit_a_default_worker_stack() {
    std::thread::Builder::new()
        .stack_size(WORKER_STACK)
        .spawn(deploy_and_roll_back)
        .expect("thread")
        .join()
        .expect("the deploy tools panicked")
        .expect("the deploy tools failed");
}

#[laravel::test]
async fn deploy_and_roll_back(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let workspace = Workspace::open(&owner, "Team", false).await?;
    let service = stack(&owner, &workspace, "web").await?.service;
    token(&owner, &workspace, TOKEN, &ALL).await?;
    let earlier = deployment(&service, DeploymentStatus::Succeeded).await?;
    deployment(&service, DeploymentStatus::Succeeded).await?;
    let queue = queue::fake();

    let (failed, queued) = call(&app, TOKEN, "deploy_service", json!({ "service_id": service.id })).await;
    assert!(!failed, "{queued}");
    let (failed, cancelled) = call(
        &app,
        TOKEN,
        "cancel_deployment",
        json!({ "deployment_id": queued["id"] }),
    )
    .await;
    assert!(!failed, "{cancelled}");
    let (failed, rollback) = call(
        &app,
        TOKEN,
        "rollback_deployment",
        json!({ "deployment_id": earlier.id }),
    )
    .await;
    assert!(!failed, "{rollback}");
    queue.assert_pushed_times::<DeployService>(2);

    Ok(())
}
