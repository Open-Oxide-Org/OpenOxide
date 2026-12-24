//! Helpers shared by the workflow test binaries.
#![allow(dead_code)]

use app::jobs::RunWorkflow;
use app::models::{Project, Service, User, Workflow, WorkflowRun, WorkflowRunStep, WorkflowTriggerKind};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use workflow::{WorkflowGraph, WorkflowTrigger};

pub async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Workflow User",
        email: email,
        password: "password123",
    })
    .await
}

pub fn node(id: &str, config: Value) -> Value {
    json!({ "id": id, "config": config })
}

pub fn edge(source: &str, target: &str, port: &str) -> Value {
    json!({ "source": source, "target": target, "port": port })
}

/// A trigger followed by `steps`, each on the previous one's `next` port.
pub fn chain(steps: &[(&str, Value)]) -> Value {
    let mut nodes = vec![node("trigger", json!({ "kind": "trigger" }))];
    let mut edges = Vec::new();
    let mut previous = "trigger";
    for (id, config) in steps {
        nodes.push(node(id, config.clone()));
        edges.push(edge(previous, id, "next"));
        previous = id;
    }
    json!({ "nodes": nodes, "edges": edges })
}

pub fn inbox(title: &str) -> Value {
    json!({ "kind": "notify", "title": title, "message": "." })
}

pub async fn workflow_named(owner: &User, name: &str, trigger: Value, graph: Value) -> laravel::Result<Workflow> {
    create!(Workflow {
        user_id: owner.id,
        workspace_id: owner.active_workspace_id,
        name: name,
        trigger: serde_json::from_value::<WorkflowTrigger>(trigger).unwrap(),
        graph: serde_json::from_value::<WorkflowGraph>(graph).unwrap(),
        enabled: true,
    })
    .await
}

pub async fn manual(owner: &User, name: &str, graph: Value) -> laravel::Result<Workflow> {
    workflow_named(owner, name, json!({ "kind": "manual" }), graph).await
}

pub async fn queue(workflow: &Workflow, payload: Value) -> laravel::Result<WorkflowRun> {
    app::actions::workflows::queue_run(workflow, WorkflowTriggerKind::Manual, payload).await
}

/// Queues a run (the queue must be faked) and works its job to the end.
pub async fn run_now(app: &Application, workflow: &Workflow, payload: Value) -> laravel::Result<WorkflowRun> {
    let run = queue(workflow, payload).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    WorkflowRun::find_or_fail(run.id).await
}

pub async fn steps_of(run_id: u64) -> laravel::Result<Vec<WorkflowRunStep>> {
    WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run_id))
        .order_by(WorkflowRunStep::id.asc())
        .get()
        .await
}

pub async fn step_of(run_id: u64, node_id: &str) -> laravel::Result<WorkflowRunStep> {
    Ok(steps_of(run_id)
        .await?
        .into_iter()
        .find(|step| step.node_id == node_id)
        .unwrap_or_else(|| panic!("run {run_id} has no step {node_id}")))
}

pub async fn runs_of(workflow: &Workflow) -> laravel::Result<Vec<WorkflowRun>> {
    WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .order_by(WorkflowRun::id.asc())
        .get()
        .await
}

pub async fn service_in(owner: &User, workspace_id: Option<u64>, slug: &str) -> laravel::Result<Service> {
    let project = create!(Project {
        user_id: owner.id,
        workspace_id: workspace_id,
        name: slug,
        slug: slug,
        description: None::<String>,
    })
    .await?;
    create!(Service {
        project_id: project.id,
        name: "web",
    })
    .await
}
