//! The task itself, over a scripted transport that answers as Docker would.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{CleanupServer, CleanupServerReport, HostTask, PruneTarget, TargetStatus, TaskEvent, dispatch};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use tokio::sync::mpsc;

/// The proxy is in `proxy_state`; volume prunes fail.
#[derive(Debug)]
struct Docker {
    proxy_state: &'static str,
    ran: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl AgentTransport for Docker {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let line = request.args.join(" ");
        self.ran.lock().unwrap().push(line.clone());
        let (code, text) = if line.contains("inspect") {
            (0, self.proxy_state)
        } else if line.contains("volume prune") {
            (1, "daemon is busy")
        } else if line.contains("prune") {
            (0, "Total reclaimed space: 2kB")
        } else {
            (0, "")
        };
        let bytes = text.as_bytes().to_vec();
        let event = if code == 0 {
            ExecStreamEvent::Stdout(bytes)
        } else {
            ExecStreamEvent::Stderr(bytes)
        };
        let _ = output.send(event).await;
        Ok(code)
    }
}

async fn run(proxy_state: &'static str, targets: Vec<PruneTarget>) -> (Vec<TaskEvent>, Vec<String>) {
    let ran = Arc::default();
    let docker = Docker {
        proxy_state,
        ran: Arc::clone(&ran),
    };
    let executor = CommandExecutor::Agent(AgentExecutor::new(Arc::new(docker)));
    let task = CleanupServer {
        targets,
        proxy_container: "proxy".into(),
    };
    let (events, mut received) = mpsc::unbounded_channel();
    dispatch(task.into(), &executor, &events).await;
    drop(events);
    let mut seen = Vec::new();
    while let Some(event) = received.recv().await {
        seen.push(event);
    }
    let ran = ran.lock().unwrap().clone();
    (seen, ran)
}

fn report(events: &[TaskEvent]) -> CleanupServerReport {
    let Some(TaskEvent::Done { report }) = events.last() else {
        panic!("no report: {events:?}");
    };
    serde_json::from_value(report.clone()).unwrap()
}

#[tokio::test]
async fn every_target_is_reported_and_one_failure_does_not_stop_the_rest() {
    let (events, ran) = run("running", vec![PruneTarget::Volumes, PruneTarget::Networks]).await;

    let targets = report(&events).targets;
    assert_eq!(targets[0].status, TargetStatus::Failed);
    assert_eq!(targets[0].detail.as_deref(), Some("daemon is busy"));
    assert_eq!(targets[1].status, TargetStatus::Succeeded);
    assert_eq!(targets[1].reclaimed_bytes, 2000);
    assert!(ran.last().unwrap().contains("system df"), "{ran:?}");

    assert_eq!(
        events[..3],
        [
            TaskEvent::Step {
                message: "Pruning volumes".into()
            },
            TaskEvent::Log {
                text: "volumes: daemon is busy".into()
            },
            TaskEvent::Progress { completed: 1, total: 2 },
        ]
    );
}

#[tokio::test]
async fn a_stopped_proxy_keeps_its_containers() {
    let (events, ran) = run("exited", vec![PruneTarget::Containers]).await;

    assert_eq!(report(&events).targets[0].status, TargetStatus::Skipped);
    assert!(!ran.iter().any(|line| line.contains("prune")), "{ran:?}");
}

/// A newer panel and an older host must agree on these names.
#[test]
fn tasks_and_events_keep_their_wire_names() {
    let task = HostTask::from(CleanupServer {
        targets: vec![PruneTarget::BuildCache],
        proxy_container: "proxy".into(),
    });
    assert_eq!(
        serde_json::to_string(&task).unwrap(),
        r#"{"task":"cleanup_server","targets":["build_cache"],"proxy_container":"proxy"}"#
    );
    assert_eq!(
        serde_json::to_string(&TaskEvent::Progress { completed: 1, total: 2 }).unwrap(),
        r#"{"event":"progress","completed":1,"total":2}"#
    );
    assert!(serde_json::from_str::<HostTask>(r#"{"task":"deploy"}"#).is_err());
}

/// The exact bytes `0.1.2+2175d1da78d1` hosts read and write.
#[test]
fn cleanup_server_serializes_as_deployed_hosts_expect() {
    let json = r#"{"task":"cleanup_server","targets":["images","containers","volumes","build_cache","networks"],"proxy_container":"openoxide-traefik"}"#;
    let task = HostTask::from(CleanupServer {
        targets: vec![
            PruneTarget::Images,
            PruneTarget::Containers,
            PruneTarget::Volumes,
            PruneTarget::BuildCache,
            PruneTarget::Networks,
        ],
        proxy_container: "openoxide-traefik".into(),
    });

    assert_eq!(serde_json::to_string(&task).unwrap(), json);
    assert_eq!(serde_json::from_str::<HostTask>(json).unwrap(), task);

    let report =
        r#"{"targets":[{"target":"volumes","status":"skipped","reclaimed_bytes":0,"detail":null}],"disk_usage":null}"#;
    let parsed: CleanupServerReport = serde_json::from_str(report).unwrap();
    assert_eq!(serde_json::to_string(&parsed).unwrap(), report);
}
