//! Runs a deployment's `host_tasks`, writing what they report to the deployment log.

use std::time::Duration;

use agent_proto::rpc::{AttachExecRequest, CancelExecRequest, ExecTaskOutputKind};
use host_tasks::{Handler, HostTask, RolloutContainer, TaskEvent};
use laravel::cache;
use os::exec::CommandExecutor;
use tokio::sync::mpsc;

use super::compose_restore;
use super::rollout::{Swap, abandon_rollout, bounded};
use crate::jobs::deploy_log::{DeployLog, FLUSH_EVERY};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::tasks;

/// Hands the rollout to the server's agent, which then carries it out on its own; otherwise runs the
/// same function from here over `commands`.
pub(super) async fn run(
    link: &ServerExecutor,
    commands: &CommandExecutor,
    task: RolloutContainer,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let name = task.container.name.clone();
    let result = hand_over(link, commands, task, swap, log).await;
    undo_cut_off(commands, &name, result, swap, log).await
}

/// Puts the previous container back after a failed task that swapped `name`.
pub(super) async fn undo_cut_off<T>(
    commands: &CommandExecutor,
    name: &str,
    result: Result<T, String>,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<T, String> {
    // A task cut off mid-swap has not put things right. After one that did, this finds nothing to do.
    if result.is_err() {
        let undone = match swap.stop_host_task().await {
            Ok(()) => {
                let docker = os::OsCli::new(commands).docker();
                abandon_rollout(&docker, name, swap).await
            }
            Err(error) => Err(error),
        };
        match undone {
            Ok(Some(done)) => log.step(done).await,
            Ok(None) => {}
            Err(error) => {
                log.step(format!("Could not undo the rollout, check container {name}: {error}"))
                    .await;
            }
        }
    }
    result
}

/// [`run`] without the container swap's cleanup. After a failure the task stays recorded in `swap`,
/// so that the caller can stop it before putting anything back.
///
/// A task may hold the service's variables and registry password, so it only goes over a link this
/// process holds, never through the mailbox, which is stored.
pub(super) async fn hand_over<T: Handler>(
    link: &ServerExecutor,
    commands: &CommandExecutor,
    task: T,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<T::Report, String> {
    let task: HostTask = task.into();
    let takes_tasks = tasks::takes_tasks(link).await;
    let (sender, received) = mpsc::unbounded_channel();
    let work = async move {
        let mut on_event = forward(swap, sender);
        if takes_tasks && let Some(report) = on_host(link, &task, swap, &mut on_event).await? {
            return Ok(report);
        }
        tasks::from_here(Some(link), commands, task, &mut on_event)
            .await
            .map_err(String::from)
    };
    let (result, ()) = tokio::join!(work, write_events(received, log));
    report_of::<T>(result?)
}

/// [`hand_over`] for a task only a linked host runs. `None` when it cannot take it, and so has
/// started nothing.
pub(super) async fn on_linked_host<T: Handler>(
    link: &ServerExecutor,
    task: T,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<Option<T::Report>, String> {
    if !tasks::takes_tasks(link).await {
        return Ok(None);
    }
    let task: HostTask = task.into();
    let (sender, received) = mpsc::unbounded_channel();
    let work = async move {
        let mut on_event = forward(swap, sender);
        on_host(link, &task, swap, &mut on_event).await
    };
    let (result, ()) = tokio::join!(work, write_events(received, log));
    result?.map(report_of::<T>).transpose()
}

fn forward(swap: &Swap, sender: mpsc::UnboundedSender<TaskEvent>) -> impl FnMut(&TaskEvent) + Send + '_ {
    move |event| match event {
        // Recorded at once: cancelling drops whatever is still waiting to be logged.
        TaskEvent::Rollout { stage } => swap.mark_rollout(*stage),
        // Also kept from the log: a compose snapshot holds the service's variables.
        TaskEvent::Compose { stage } => compose_restore::track(swap, stage.clone()),
        // The writer outlives the task.
        event => drop(sender.send(event.clone())),
    }
}

async fn on_host(
    link: &ServerExecutor,
    task: &HostTask,
    swap: &Swap,
    on_event: &mut (impl FnMut(&TaskEvent) + Send),
) -> Result<Option<serde_json::Value>, String> {
    let command_id = laravel::str::random(32);
    swap.keep_host_task(link, Some(command_id.clone()));
    if let Some(service) = swap.service_id() {
        cache::put(&host_task_key(service, link.server_id()), &command_id, HOST_TASK_TTL)
            .await
            .map_err(|error| error.to_string())?;
    }
    match tasks::on_link(link, task, command_id, on_event).await {
        Ok(report) => {
            // Finished, or never started.
            swap.keep_host_task(link, None);
            if let Some(service) = swap.service_id() {
                forget_host_task(service, link).await;
            }
            Ok(report)
        }
        Err(error) => Err(error.to_string()),
    }
}

fn report_of<T: Handler>(report: serde_json::Value) -> Result<T::Report, String> {
    serde_json::from_value(report).map_err(|error| format!("Unreadable task report: {error}"))
}

/// [`hand_over`] for one step of a deployment: a host that lost the link may still be at it, so a
/// failed step is stopped before anything else is done.
pub(super) async fn step<T: Handler>(
    link: &ServerExecutor,
    commands: &CommandExecutor,
    task: T,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<T::Report, String> {
    let done = hand_over(link, commands, task, swap, log).await;
    if done.is_err()
        && let Err(error) = swap.stop_host_task().await
    {
        log.step(format!("Could not stop the task on the host: {error}")).await;
    }
    done
}

/// Writes a task's steps and output to the log until the task is done with `events`.
pub async fn write_events(mut events: mpsc::UnboundedReceiver<TaskEvent>, log: &mut DeployLog) {
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(TaskEvent::Step { message }) => log.step(message).await,
                Some(TaskEvent::Log { text }) => log.output_live(&format!("{text}\n")).await,
                Some(_) => {}
                None => return,
            },
            // A command that goes silent must not hold back the lines it already printed.
            () = tokio::time::sleep(FLUSH_EVERY), if log.has_unflushed() => log.flush_lines().await,
        }
    }
}

/// Longer than any deployment may take.
const HOST_TASK_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Where the task a deployment has handed to `server_id` is kept, to outlive the worker.
pub fn host_task_key(service_id: u64, server_id: u64) -> String {
    format!("services.{service_id}.servers.{server_id}.host_task")
}

/// A failure here only costs the next deployment a cancel of a task that has already ended.
pub(super) async fn forget_host_task(service_id: u64, link: &ServerExecutor) {
    if let Err(error) = cache::forget(&host_task_key(service_id, link.server_id())).await {
        tracing::warn!(service_id, %error, "could not forget the finished host task");
    }
}

/// Stops the task a deployment whose worker died left running on the host, which would otherwise go
/// on renaming and removing this service's containers under its successor.
pub(crate) async fn stop_orphaned_task(link: &ServerExecutor, service_id: u64) -> Result<bool, String> {
    if !tasks::takes_tasks(link).await {
        return Ok(false);
    }
    let key = host_task_key(service_id, link.server_id());
    let Some(command_id) = cache::get::<String>(&key).await.map_err(|error| error.to_string())? else {
        return Ok(false);
    };
    // Its progress says nothing about the deployment that replaces it.
    bounded(stop(link, &command_id, &Swap::default())).await?;
    // A newer deployment may have recorded its own task in the meantime.
    if cache::get::<String>(&key).await.map_err(|error| error.to_string())? == Some(command_id) {
        forget_host_task(service_id, link).await;
    }
    Ok(true)
}

const RECONNECT: Duration = Duration::from_secs(1);

/// Cancels a task on its host and waits for it to end, replaying its events for the last stage it
/// reached.
pub(super) async fn stop(link: &ServerExecutor, command_id: &str, swap: &Swap) -> Result<(), String> {
    loop {
        let Some(client) = link.agent_client().await else {
            tokio::time::sleep(RECONNECT).await;
            continue;
        };
        let cancel = CancelExecRequest {
            command_id: command_id.to_string(),
        };
        let attach = AttachExecRequest {
            command_id: command_id.to_string(),
            after_seq: 0,
        };
        let ended = async {
            client.cancel_exec(cancel).await?;
            let mut frames = client.attach_exec(attach).await?;
            let mut pending = Vec::new();
            while let Some(frame) = frames.message().await? {
                if frame.kind != ExecTaskOutputKind::Stdout {
                    continue;
                }
                pending.extend(frame.data);
                while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = pending.drain(..=end).collect();
                    match serde_json::from_slice(&line) {
                        Ok(TaskEvent::Rollout { stage }) => swap.mark_rollout(stage),
                        Ok(TaskEvent::Compose { stage }) => compose_restore::track(swap, stage),
                        _ => {}
                    }
                }
            }
            Ok::<_, agent_proto::Status>(())
        };
        match ended.await {
            Ok(()) => return Ok(()),
            // The host never received it.
            Err(status) if status.code() == agent_proto::Code::NotFound => return Ok(()),
            Err(status) if crate::services::server::executor::is_link_error(&status) => {
                tokio::time::sleep(RECONNECT).await;
            }
            Err(status) => return Err(status.message().to_string()),
        }
    }
}
