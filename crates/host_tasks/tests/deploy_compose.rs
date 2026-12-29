//! The compose, stack and proxy tasks over a scripted transport that answers as Docker would.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{
    ComposeFiles, ComposeUp, DeployStack, HostTask, ReplaceProxyContainer, Secret, TaskEvent, WriteProxyRoute, dispatch,
};
use os::docker::core::Port;
use os::docker::handles::RestartPolicy;
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use tokio::sync::mpsc;

/// `answer` maps a command line to its exit code and output.
struct Host<F> {
    answer: F,
    ran: Arc<Mutex<Vec<String>>>,
}

impl<F> std::fmt::Debug for Host<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Host")
    }
}

#[async_trait]
impl<F> AgentTransport for Host<F>
where
    F: Fn(&str) -> (i32, &'static str) + Send + Sync,
{
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let line = format!("{} {}", request.program, request.args.join(" "));
        let (code, text) = (self.answer)(&line);
        self.ran.lock().unwrap().push(line);
        let bytes = text.as_bytes().to_vec();
        let event = match code {
            0 => ExecStreamEvent::Stdout(bytes),
            _ => ExecStreamEvent::Stderr(bytes),
        };
        let _ = output.send(event).await;
        Ok(code)
    }
}

async fn run(
    task: impl Into<HostTask>,
    answer: impl Fn(&str) -> (i32, &'static str) + Send + Sync + 'static,
) -> (Vec<TaskEvent>, Vec<String>) {
    let ran = Arc::default();
    let host = Host {
        answer,
        ran: Arc::clone(&ran),
    };
    let executor = CommandExecutor::Agent(AgentExecutor::new(Arc::new(host)));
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

fn compose_up() -> ComposeUp {
    ComposeUp {
        files: ComposeFiles {
            project: "shop".into(),
            file: "/srv/shop/docker-compose.yml".into(),
            env_path: "/srv/shop/.env".into(),
        },
        custom: Vec::new(),
        build: false,
        pull: true,
        ready_cap_secs: 600,
    }
}

fn count(ran: &[String], needle: &str) -> usize {
    ran.iter().filter(|line| line.contains(needle)).count()
}

#[tokio::test(start_paused = true)]
async fn containers_on_a_deleted_network_are_removed_and_started_again() {
    let ups = Mutex::new(0);
    let (events, ran) = run(compose_up(), move |line| {
        if line.contains(" up ") {
            let mut ups = ups.lock().unwrap();
            *ups += 1;
            if *ups == 1 {
                return (1, "network 4f2a9c1b7d3e8a5f not found");
            }
        }
        (0, "")
    })
    .await;

    assert!(matches!(events.last(), Some(TaskEvent::Done { .. })), "{events:?}");
    assert_eq!(count(&ran, " up "), 2, "{ran:#?}");
    assert_eq!(count(&ran, " down "), 1, "{ran:#?}");
    assert!(!ran.iter().any(|line| line.contains("--volumes")), "{ran:#?}");
}

#[tokio::test(start_paused = true)]
async fn a_container_that_exits_fails_the_task_after_reporting_it() {
    let (events, ran) = run(compose_up(), |line| {
        if line.contains(" ps ") && line.contains("json") {
            (
                0,
                r#"{"Name":"shop-web-1","Service":"web","State":"exited","ExitCode":1}"#,
            )
        } else {
            (0, "")
        }
    })
    .await;

    let Some(TaskEvent::Error { message }) = events.last() else {
        panic!("{events:?}");
    };
    assert!(message.starts_with("Health check failed: web is exited"), "{message}");
    assert_eq!(count(&ran, " logs "), 1, "{ran:#?}");
}

#[test]
fn stack_variables_and_route_configs_travel_and_are_never_printed() {
    let stack = HostTask::from(DeployStack {
        project: "shop".into(),
        file: "/srv/shop/docker-compose.yml".into(),
        overrides: Vec::new(),
        flags: Vec::new(),
        env: vec![("TOKEN".into(), Secret::new("env-s3cret"))],
    });
    let route = HostTask::from(WriteProxyRoute {
        dir: "/proxy/dynamic".into(),
        file: "svc.yml".into(),
        config: Some(Secret::new("hash-s3cret")),
    });

    for (task, name, secret) in [
        (stack, "deploy_stack", "env-s3cret"),
        (route, "write_proxy_route", "hash-s3cret"),
    ] {
        assert!(!format!("{task:?}").contains("s3cret"), "{task:?}");
        let wire = serde_json::to_string(&task).unwrap();
        assert!(wire.contains(secret), "{wire}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&wire).unwrap()["task"], name);
    }
}

#[tokio::test]
async fn a_route_file_name_cannot_leave_its_directory() {
    let task = WriteProxyRoute {
        dir: "/proxy/dynamic".into(),
        file: "../traefik.yml".into(),
        config: None,
    };

    let (events, ran) = run(task, |_| (0, "")).await;

    assert!(matches!(events.last(), Some(TaskEvent::Error { .. })), "{events:?}");
    assert!(ran.is_empty(), "{ran:#?}");
}

#[tokio::test]
async fn an_unchanged_route_is_neither_backed_up_nor_rewritten() {
    let task = WriteProxyRoute {
        dir: "/proxy/dynamic".into(),
        file: "svc.yml".into(),
        config: Some(Secret::new("http: {}\n")),
    };

    let (events, ran) = run(task, |line| {
        if line.starts_with("cat ") {
            (0, "http: {}\n")
        } else {
            (0, "")
        }
    })
    .await;

    assert!(matches!(events.last(), Some(TaskEvent::Done { .. })), "{events:?}");
    assert_eq!(count(&ran, "svc.yml.bak"), 0, "{ran:#?}");
    assert_eq!(count(&ran, "svc.yml.") + count(&ran, "dd "), 0, "{ran:#?}");
}

#[tokio::test]
async fn the_proxy_container_is_removed_before_its_replacement_starts() {
    let task = ReplaceProxyContainer {
        name: "proxy".into(),
        image: "traefik:v3".into(),
        network: "web".into(),
        ports: vec![Port::tcp(80, 80)],
        mounts: Vec::new(),
        restart: RestartPolicy::UnlessStopped,
        extra_network: Some("swarm-web".into()),
    };

    let (events, ran) = run(task, |_| (0, "")).await;

    assert!(matches!(events.last(), Some(TaskEvent::Done { .. })), "{events:?}");
    let position = |needle: &str| ran.iter().position(|line| line.contains(needle)).unwrap();
    assert!(position("rm ") < position("run "), "{ran:#?}");
    assert!(
        position("run ") < position("network connect swarm-web proxy"),
        "{ran:#?}"
    );
}
