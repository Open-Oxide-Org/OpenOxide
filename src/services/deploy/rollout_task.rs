//! Runs a deployment's `host_tasks`, writing what they report to the deployment log.

use std::time::Duration;

use agent_proto::rpc::{AttachExecRequest, CancelExecRequest, ExecTaskOutputKind};
use host_tasks::{Handler, HostTask, RolloutContainer, TaskEvent};
use os::exec::CommandExecutor;
use tokio::sync::mpsc;

use super::rollout::{Swap, abandon_rollout};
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

    // A task cut off mid-swap has not put things right. After one that did, this finds nothing to do.
    if result.is_err() {
        let undone = match swap.stop_host_task().await {
            Ok(()) => {
                let docker = os::OsCli::new(commands).docker();
                abandon_rollout(&docker, &name, swap).await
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
        let mut on_event = |event: &TaskEvent| match event {
            // Recorded at once: cancelling drops whatever is still waiting to be logged.
            TaskEvent::Rollout { stage } => swap.mark_rollout(*stage),
            // The writer outlives the task.
            event => drop(sender.send(event.clone())),
        };
        if takes_tasks {
            let command_id = laravel::str::random(32);
            swap.keep_host_task(link, Some(command_id.clone()));
            match tasks::on_link(link, &task, command_id, &mut on_event).await {
                Ok(Some(report)) => {
                    swap.keep_host_task(link, None);
                    return Ok(report);
                }
                // Nothing was started.
                Ok(None) => swap.keep_host_task(link, None),
                Err(error) => return Err(error.to_string()),
            }
        }
        tasks::from_here(commands, task, &mut on_event)
            .await
            .map_err(String::from)
    };
    let (result, ()) = tokio::join!(work, write_events(received, log));
    serde_json::from_value(result?).map_err(|error| format!("Unreadable task report: {error}"))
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
                    if let Ok(TaskEvent::Rollout { stage }) = serde_json::from_slice(&line) {
                        swap.mark_rollout(stage);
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
