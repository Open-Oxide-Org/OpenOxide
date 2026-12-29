//! The rollout task over a scripted transport that answers as Docker would.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{
    ContainerSpec, HostTask, ImageSource, Publish, RegistrySignIn, RolloutContainer, RolloutStage, RuntimeOptions,
    Secret, TaskEvent, dispatch,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use tokio::sync::mpsc;

/// The container `web` is running; `state` is what a new one reports.
#[derive(Debug)]
struct Docker {
    state: &'static str,
    ran: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl AgentTransport for Docker {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let line = request.args.join(" ");
        self.ran.lock().unwrap().push(line.clone());
        let text = if line.contains("State.Status") {
            self.state
        } else if line.contains("name=^/web$") {
            "web"
        } else if line.contains("pull") {
            "layer one\nlayer two\n"
        } else {
            ""
        };
        let _ = output.send(ExecStreamEvent::Stdout(text.as_bytes().to_vec())).await;
        Ok(0)
    }
}

fn task(source: ImageSource) -> RolloutContainer {
    RolloutContainer {
        container: ContainerSpec {
            name: "web".into(),
            service_id: 7,
            image: "nginx:1.27".into(),
            env: BTreeMap::from([("API_KEY".into(), "env-s3cret".into())]),
            publish: Some(Publish {
                host_ip: Some("127.0.0.1".into()),
                host: 8080,
                container: 80,
            }),
            network: Some("proxy".into()),
            mount: None,
            entrypoint: None,
            command: vec!["--requirepass".into(), "cmd-s3cret".into()],
            memory: Some("512m".parse().unwrap()),
            cpus: Some("1.5".parse().unwrap()),
            options: RuntimeOptions {
                labels: vec![("a".into(), "label-s3cret".into())],
                ..RuntimeOptions::default()
            },
        },
        source,
        registry: Some(RegistrySignIn {
            host: "registry.example.com".into(),
            username: "bot".into(),
            password: Secret::new("registry-s3cret"),
        }),
        proxy_network: "proxy".into(),
        ready_cap_secs: 600,
        restore_secs: 30,
    }
}

async fn run(state: &'static str, task: RolloutContainer) -> (Vec<TaskEvent>, Vec<String>) {
    let ran = Arc::default();
    let docker = Docker {
        state,
        ran: Arc::clone(&ran),
    };
    let executor = CommandExecutor::Agent(AgentExecutor::new(Arc::new(docker)));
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

fn stages(events: &[TaskEvent]) -> Vec<RolloutStage> {
    events
        .iter()
        .filter_map(|event| match event {
            TaskEvent::Rollout { stage } => Some(*stage),
            _ => None,
        })
        .collect()
}

fn position(ran: &[String], needle: &str) -> usize {
    ran.iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no {needle}: {ran:#?}"))
}

#[tokio::test(start_paused = true)]
async fn a_pulled_image_is_proven_before_it_replaces_the_container() {
    let (events, ran) = run("running|0|healthy", task(ImageSource::Pulled)).await;

    assert!(matches!(events.last(), Some(TaskEvent::Done { .. })), "{events:?}");
    assert!(events.contains(&TaskEvent::Log {
        text: "layer two".into()
    }));
    assert_eq!(
        stages(&events),
        [
            RolloutStage::Trial,
            RolloutStage::Idle,
            RolloutStage::Replacing,
            RolloutStage::Idle,
            RolloutStage::Idle
        ]
    );
    assert!(position(&ran, "login") < position(&ran, "pull"));
    assert!(position(&ran, "pull") < position(&ran, "web-candidate"));
    assert!(position(&ran, "web-candidate") < position(&ran, "rename web web-previous"));
}

#[tokio::test(start_paused = true)]
async fn a_release_that_fails_leaves_the_running_container_alone() {
    let (events, ran) = run("exited|0|", task(ImageSource::Pulled)).await;

    let Some(TaskEvent::Error { message }) = events.last() else {
        panic!("{events:?}");
    };
    assert!(message.contains("previous container was not touched"), "{message}");
    assert!(!ran.iter().any(|line| line.contains("rename")), "{ran:#?}");
}

#[test]
fn secrets_travel_in_the_task_and_are_never_printed() {
    let request = task(ImageSource::Pulled);
    let printed = format!("{request:?} {:?}", HostTask::from(request.clone()));
    assert!(!printed.contains("s3cret"), "{printed}");

    let wire = serde_json::to_string(&HostTask::from(request.clone())).unwrap();
    assert!(wire.contains("registry-s3cret") && wire.contains("env-s3cret"));
    assert_eq!(
        serde_json::from_str::<HostTask>(&wire).unwrap(),
        HostTask::from(request)
    );
}

/// A newer panel and an older host must agree on these names.
#[test]
fn the_task_and_its_stages_keep_their_wire_names() {
    let wire = serde_json::to_value(HostTask::from(task(ImageSource::Database {
        data_dir: "/data".into(),
        postgres: true,
    })))
    .unwrap();
    assert_eq!(wire["task"], "rollout_container");
    assert_eq!(wire["source"]["source"], "database");
    assert_eq!(
        serde_json::to_string(&TaskEvent::Rollout {
            stage: RolloutStage::Replacing
        })
        .unwrap(),
        r#"{"event":"rollout","stage":"replacing"}"#
    );
}
