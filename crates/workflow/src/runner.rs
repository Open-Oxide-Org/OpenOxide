use std::collections::BTreeSet;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::graph::{GraphError, WorkflowGraph};
use crate::node::{ConditionOperator, NodeConfig, Port};
use crate::status::{RunStatus, StepStatus};
use crate::template::{Context, render, render_shell};

const CANCEL_POLL: Duration = Duration::from_secs(1);

/// How a node ended, as the host application reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    pub success: bool,
    pub output: String,
    pub exit_code: Option<i32>,
}

impl StepResult {
    pub fn succeeded(output: impl Into<String>) -> Self {
        Self {
            success: true,
            output: output.into(),
            exit_code: None,
        }
    }

    pub fn failed(output: impl Into<String>) -> Self {
        Self {
            success: false,
            output: output.into(),
            exit_code: None,
        }
    }

    pub fn with_exit_code(mut self, exit_code: Option<i32>) -> Self {
        self.exit_code = exit_code;
        self
    }
}

/// A step changing state, pushed to [`NodeExecutor::step_changed`] as the run advances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepUpdate {
    pub node_id: String,
    pub status: StepStatus,
    pub output: Option<String>,
    pub exit_code: Option<i32>,
    /// The port the run left the node by, once it finished.
    pub port: Option<Port>,
}

/// The host application's side of a run: it executes the nodes that reach outside the process.
/// Trigger, condition and delay nodes run inside the crate.
#[async_trait]
pub trait NodeExecutor: Send + Sync {
    /// Runs one node. Text fields of `config` already have their templates rendered.
    async fn execute(&self, node_id: &str, config: &NodeConfig) -> StepResult;

    async fn step_changed(&self, _update: &StepUpdate) {}

    /// A delay longer than this ends the call to [`run_from`] with [`Outcome::Waiting`] instead of
    /// holding the worker. `None` waits in place.
    fn delay_limit(&self) -> Option<Duration> {
        None
    }

    /// The longest delay that may be waited out in place; a longer one fails the step. `None` allows
    /// any.
    fn max_wait(&self) -> Option<Duration> {
        None
    }

    /// Polled between steps and during delays; a cancelled run skips what is left.
    async fn is_cancelled(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRecord {
    pub node_id: String,
    pub status: StepStatus,
    pub output: String,
    pub exit_code: Option<i32>,
    pub port: Option<Port>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunReport {
    pub status: RunStatus,
    pub steps: Vec<StepRecord>,
}

/// Where a run stopped to wait out a delay, enough to carry on from the same place later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// Position of the delay node in topological order.
    pub cursor: usize,
    /// The delay it waits out, in seconds.
    pub delay_secs: u64,
    /// Nodes an edge led to so far.
    pub taken: Vec<String>,
    /// Nodes that finished before the delay.
    pub steps: Vec<StepRecord>,
}

/// A run parked at a delay node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub node_id: String,
    pub seconds: u64,
    pub checkpoint: Checkpoint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Finished(RunReport),
    Waiting(Waiting),
}

/// Walks the graph to the end, waiting out long delays in place.
pub async fn run(graph: &WorkflowGraph, trigger: Value, executor: &dyn NodeExecutor) -> Result<RunReport, GraphError> {
    let mut checkpoint = None;
    loop {
        match run_from(graph, trigger.clone(), checkpoint.take(), executor).await? {
            Outcome::Finished(report) => return Ok(report),
            Outcome::Waiting(waiting) => {
                if wait(waiting.seconds, executor).await.success {
                    checkpoint = Some(waiting.checkpoint);
                } else {
                    return cancelled_report(graph, waiting.checkpoint);
                }
            }
        }
    }
}

/// What remains of a run cancelled while it waited: everything after the delay is skipped.
fn cancelled_report(graph: &WorkflowGraph, checkpoint: Checkpoint) -> Result<RunReport, GraphError> {
    let order = graph.topological_order()?;
    let mut steps = checkpoint.steps;
    for id in order.into_iter().skip(checkpoint.cursor) {
        steps.push(StepRecord {
            node_id: id.to_string(),
            status: StepStatus::Skipped,
            output: String::new(),
            exit_code: None,
            port: None,
        });
    }

    Ok(RunReport {
        status: RunStatus::Cancelled,
        steps,
    })
}

/// Walks the graph in topological order, from the start or from where a [`Checkpoint`] left off. A
/// node runs when an edge leading to it was taken; the rest are skipped. A failed node follows its
/// `error` edges; without one the run stops and fails.
pub async fn run_from(
    graph: &WorkflowGraph,
    trigger: Value,
    checkpoint: Option<Checkpoint>,
    executor: &dyn NodeExecutor,
) -> Result<Outcome, GraphError> {
    graph.validate()?;
    let order = graph.topological_order()?;
    let mut context = Context::new(trigger);
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut steps = Vec::with_capacity(order.len());
    let (mut failed, mut cancelled) = (false, false);
    let mut resumed_delay = None;
    let mut first = 0;

    match checkpoint {
        Some(checkpoint) => {
            for record in &checkpoint.steps {
                context.record_step(
                    &record.node_id,
                    status_name(record.status),
                    &record.output,
                    record.exit_code,
                );
            }
            taken.extend(checkpoint.taken);
            steps = checkpoint.steps;
            first = checkpoint.cursor;
            resumed_delay = Some(checkpoint.delay_secs);
        }
        None => {
            if let Some(trigger) = graph.trigger() {
                taken.insert(trigger.id.clone());
            }
        }
    }

    for (index, id) in order.iter().copied().enumerate().skip(first) {
        let node = graph.node(id).expect("ordered ids come from the graph");
        if !failed && !cancelled && taken.contains(id) && executor.is_cancelled().await {
            cancelled = true;
        }
        if failed || cancelled || !taken.contains(id) {
            let record = StepRecord {
                node_id: id.to_string(),
                status: StepStatus::Skipped,
                output: String::new(),
                exit_code: None,
                port: None,
            };
            context.record_step(id, status_name(record.status), "", None);
            notify(executor, &record, false).await;
            steps.push(record);
            continue;
        }

        let resumed_here = index == first && resumed_delay.is_some();
        if let NodeConfig::Delay { amount, unit } = &node.config
            && !resumed_here
        {
            let seconds = amount.saturating_mul(unit.seconds());
            if executor.delay_limit().is_some_and(|limit| seconds > limit.as_secs()) {
                executor
                    .step_changed(&StepUpdate {
                        node_id: id.to_string(),
                        status: StepStatus::Waiting,
                        output: None,
                        exit_code: None,
                        port: None,
                    })
                    .await;
                return Ok(Outcome::Waiting(Waiting {
                    node_id: id.to_string(),
                    seconds,
                    checkpoint: Checkpoint {
                        cursor: index,
                        delay_secs: seconds,
                        taken: taken.iter().cloned().collect(),
                        steps,
                    },
                }));
            }
        }

        executor
            .step_changed(&StepUpdate {
                node_id: id.to_string(),
                status: StepStatus::Running,
                output: None,
                exit_code: None,
                port: None,
            })
            .await;
        let (result, branch) = match (&node.config, resumed_here) {
            (NodeConfig::Delay { .. }, true) => (
                StepResult::succeeded(format!("Waited {}s.", resumed_delay.unwrap_or_default())),
                None,
            ),
            _ => execute(node.id.as_str(), &node.config, &context, executor).await,
        };
        let port = match (result.success, branch) {
            (true, Some(port)) => port,
            (true, None) => Port::Next,
            (false, _) => Port::Error,
        };
        let status = if result.success {
            StepStatus::Succeeded
        } else {
            StepStatus::Failed
        };
        context.record_step(id, status_name(status), &result.output, result.exit_code);
        let record = StepRecord {
            node_id: id.to_string(),
            status,
            output: result.output,
            exit_code: result.exit_code,
            port: Some(port),
        };
        notify(executor, &record, true).await;
        steps.push(record);

        let mut followed = false;
        for edge in graph.edges.iter().filter(|edge| edge.source == id && edge.port == port) {
            taken.insert(edge.target.clone());
            followed = true;
        }
        if !result.success && !followed {
            failed = true;
        }
        if executor.is_cancelled().await {
            cancelled = true;
        }
    }

    let status = if cancelled {
        RunStatus::Cancelled
    } else if failed {
        RunStatus::Failed
    } else {
        RunStatus::Succeeded
    };
    Ok(Outcome::Finished(RunReport { status, steps }))
}

async fn notify(executor: &dyn NodeExecutor, record: &StepRecord, with_output: bool) {
    executor
        .step_changed(&StepUpdate {
            node_id: record.node_id.clone(),
            status: record.status,
            output: with_output.then(|| record.output.clone()),
            exit_code: record.exit_code,
            port: record.port,
        })
        .await;
}

fn status_name(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Succeeded => "succeeded",
        StepStatus::Failed => "failed",
        StepStatus::Pending => "pending",
        StepStatus::Running => "running",
        StepStatus::Waiting => "waiting",
        StepStatus::Skipped => "skipped",
    }
}

/// The result of a node and, for a condition, the branch it chose.
async fn execute(
    node_id: &str,
    config: &NodeConfig,
    context: &Context,
    executor: &dyn NodeExecutor,
) -> (StepResult, Option<Port>) {
    match config {
        NodeConfig::Trigger => (StepResult::succeeded(context.trigger.to_string()), None),
        NodeConfig::Condition { left, operator, right } => {
            let holds = evaluate(*operator, &render(left, context), &render(right, context));
            let port = if holds { Port::True } else { Port::False };
            (StepResult::succeeded(holds.to_string()), Some(port))
        }
        NodeConfig::Delay { amount, unit } => {
            let seconds = amount.saturating_mul(unit.seconds());
            match executor.max_wait() {
                Some(limit) if seconds > limit.as_secs() => (
                    StepResult::failed(format!(
                        "A delay inside a sub-workflow can be at most {}s.",
                        limit.as_secs()
                    )),
                    None,
                ),
                _ => (wait(seconds, executor).await, None),
            }
        }
        other => (executor.execute(node_id, &render_config(other, context)).await, None),
    }
}

async fn wait(seconds: u64, executor: &dyn NodeExecutor) -> StepResult {
    let mut remaining = Duration::from_secs(seconds);
    while !remaining.is_zero() {
        if executor.is_cancelled().await {
            return StepResult::failed("Cancelled while waiting.");
        }
        let chunk = remaining.min(CANCEL_POLL);
        tokio::time::sleep(chunk).await;
        remaining -= chunk;
    }
    StepResult::succeeded(format!("Waited {seconds}s."))
}

fn evaluate(operator: ConditionOperator, left: &str, right: &str) -> bool {
    match operator {
        ConditionOperator::Equals => left.trim() == right.trim(),
        ConditionOperator::NotEquals => left.trim() != right.trim(),
        ConditionOperator::Contains => left.contains(right),
        ConditionOperator::NonEmpty => !left.trim().is_empty(),
        ConditionOperator::ExitCodeZero => left.trim() == "0",
        ConditionOperator::Empty => left.trim().is_empty(),
        ConditionOperator::StartsWith => left.trim_start().starts_with(right),
        ConditionOperator::EndsWith => left.trim_end().ends_with(right),
        ConditionOperator::GreaterThan => numbers(left, right).is_some_and(|(left, right)| left > right),
        ConditionOperator::LessThan => numbers(left, right).is_some_and(|(left, right)| left < right),
    }
}

fn numbers(left: &str, right: &str) -> Option<(f64, f64)> {
    Some((left.trim().parse().ok()?, right.trim().parse().ok()?))
}

/// The config with `{{…}}` templates in its text fields replaced by values.
pub fn render_config(config: &NodeConfig, context: &Context) -> NodeConfig {
    match config {
        NodeConfig::RunCommand {
            server_id,
            command,
            timeout_secs,
        } => NodeConfig::RunCommand {
            server_id: *server_id,
            command: render_shell(command, context),
            timeout_secs: *timeout_secs,
        },
        NodeConfig::HttpRequest {
            method,
            url,
            headers,
            body,
        } => NodeConfig::HttpRequest {
            method: *method,
            url: render(url, context),
            headers: headers
                .iter()
                .map(|(name, value)| (name.clone(), render(value, context)))
                .collect(),
            body: body.as_deref().map(|body| render(body, context)),
        },
        NodeConfig::Notify {
            channel_id,
            title,
            message,
        } => NodeConfig::Notify {
            channel_id: *channel_id,
            title: render(title, context),
            message: render(message, context),
        },
        other => other.clone(),
    }
}
