//! A Swarm release, a mesh tunnel and a service's start or restart, each as one task over a
//! scripted transport that answers as the host would.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{
    ApplyWireguard, ComposeAction, ComposeFiles, ConfirmWireguard, HostTask, LifecycleReport, LifecycleTarget,
    PreflightCheck, ReleaseSwarmService, RevertWireguard, RolloutStage, Secret, ServiceLifecycle, SwarmReleaseReport,
    SwarmStack, SwarmWait, TaskEvent, WireguardApplied, WireguardSetup, dispatch,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use serde_json::json;
use tokio::sync::mpsc;

type Answer = Box<dyn Fn(&str, &[String]) -> (i32, String) + Send + Sync>;

/// `answer` maps a command line, after those already run, to its exit code and output.
struct Host {
    answer: Answer,
    ran: Arc<Mutex<Vec<String>>>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Host")
    }
}

#[async_trait]
impl AgentTransport for Host {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let stdin = String::from_utf8_lossy(&request.stdin).into_owned();
        let line = format!("{} {} <{stdin}", request.program, request.args.join(" "));
        let (code, text) = (self.answer)(&line, &self.ran.lock().unwrap());
        self.ran.lock().unwrap().push(line);
        let bytes = text.into_bytes();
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
    answer: impl Fn(&str, &[String]) -> (i32, String) + Send + Sync + 'static,
) -> (Vec<TaskEvent>, Vec<String>) {
    let ran = Arc::default();
    let host = Host {
        answer: Box::new(answer),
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

fn report<T: serde::de::DeserializeOwned>(events: &[TaskEvent]) -> T {
    let Some(TaskEvent::Done { report }) = events.last() else {
        panic!("{events:?}");
    };
    serde_json::from_value(report.clone()).unwrap()
}

fn failure(events: &[TaskEvent]) -> &str {
    let Some(TaskEvent::Error { message }) = events.last() else {
        panic!("{events:?}");
    };
    message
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

fn ran_any(ran: &[String], needle: &str) -> bool {
    ran.iter().any(|line| line.contains(needle))
}

fn release() -> ReleaseSwarmService {
    ReleaseSwarmService {
        stack: SwarmStack {
            stack: "openoxide-svc-1".into(),
            file: "/srv/1/stack.yml".into(),
            yaml: Secret::new("services: {} # stack-s3cret"),
            service_id: "1".into(),
            configs: Vec::new(),
            secrets: Vec::new(),
            local_image: false,
            manager: "manager-1".into(),
        },
        service: "openoxide-svc-1_app".into(),
        wait: SwarmWait {
            timeout_ms: 600_000,
            replicas: 1,
            job: false,
            completions: None,
        },
        keep: Vec::new(),
        statistics: None,
    }
}

/// A cluster whose service did not exist before the deploy, or was at version 3.
fn cluster(existed: bool, update: &'static str) -> impl Fn(&str, &[String]) -> (i32, String) + Send + Sync {
    move |line, ran| {
        let deployed = ran_any(ran, "stack deploy");
        if line.contains("service inspect") {
            if !deployed && !existed {
                return (1, "Error: no such service: openoxide-svc-1_app".into());
            }
            let version = if deployed { 5 } else { 3 };
            let mut service = json!({
                "ID": "svc1",
                "Version": { "Index": version },
                "Spec": {
                    "Name": "openoxide-svc-1_app",
                    "TaskTemplate": { "ForceUpdate": 0, "ContainerSpec": { "Image": "nginx:1@sha256:abc" } },
                },
            });
            if deployed && existed {
                service["UpdateStatus"] = json!({ "State": update, "StartedAt": "t0", "Message": "it went back" });
            }
            return (0, json!([service]).to_string());
        }
        if line.contains("service ps") {
            let task = json!({ "ID": "1", "Name": "app.1", "Image": "nginx", "Node": "node-a",
                "DesiredState": "Running", "CurrentState": "Running 1 second ago", "Error": "", "Ports": "" });
            return (0, task.to_string());
        }
        (0, String::new())
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_swarm_service_is_deployed_watched_and_reported_in_one_task() {
    let (events, ran) = run(release(), cluster(false, "completed")).await;

    let done: SwarmReleaseReport = report(&events);
    assert_eq!(done.previous_version, 0);
    assert_eq!(done.state, "completed");
    assert_eq!(done.image.as_deref(), Some("nginx:1@sha256:abc"));
    assert_eq!(stages(&events), [RolloutStage::SwarmFirst, RolloutStage::Idle]);
    assert!(position(&ran, "stack deploy") < position(&ran, "service ps"));
    assert!(events.contains(&TaskEvent::Step {
        message: "Running on node-a".into()
    }));
    assert!(
        !format!("{events:?}").contains("stack-s3cret"),
        "the stack file is never reported"
    );
}

#[tokio::test(start_paused = true)]
async fn a_rolled_back_swarm_update_fails_and_keeps_the_stage_to_undo() {
    let (events, ran) = run(release(), cluster(true, "rollback_completed")).await;

    assert!(failure(&events).contains("rolled back: it went back"), "{events:?}");
    assert_eq!(
        stages(&events),
        [RolloutStage::SwarmUpdating {
            version: 3,
            force_update: 0
        }]
    );
    assert!(!ran_any(&ran, "config ls"), "nothing is pruned: {ran:#?}");
}

const KEY: &str = "aPrivateKeyThatMustNotBeSeen=";

fn setup(first_join: bool, preflight: bool) -> ApplyWireguard {
    ApplyWireguard {
        setup: WireguardSetup {
            preflight: preflight.then(|| PreflightCheck {
                cidr: "10.210.0.0/24".parse().unwrap(),
                port: 51820,
            }),
            config: Secret::new(format!("[Interface]\nPrivateKey = {KEY}\n")),
            public_key: "public".into(),
            address: "10.210.0.1".parse().unwrap(),
            first_join,
            rollback_secs: 60,
        },
    }
}

/// A host with no configuration yet, whose tunnel comes up unless `starts` is false.
fn tunnel(starts: bool) -> impl Fn(&str, &[String]) -> (i32, String) + Send + Sync {
    move |line, _| {
        if line.starts_with("test ") {
            return (1, String::new());
        }
        if line.starts_with("wg show oxwg0 public-key") {
            return (0, "public\n".into());
        }
        if line.starts_with("ip -o -4 addr show") {
            return (0, "5: oxwg0    inet 10.210.0.1/24 scope global oxwg0".into());
        }
        if line.contains("is-active") {
            return (3, String::new());
        }
        if line.contains("systemctl start wg-quick") && !starts {
            return (1, "Job failed.".into());
        }
        (0, String::new())
    }
}

#[tokio::test]
async fn a_first_join_arms_the_rollback_and_leaves_it_armed() {
    let (events, ran) = run(setup(true, false), tunnel(true)).await;

    let done: WireguardApplied = report(&events);
    assert!(!done.had_config);
    assert!(position(&ran, "systemd-run") < position(&ran, "systemctl start wg-quick"));
    assert!(!ran_any(&ran, "systemctl enable"), "{ran:#?}");
    let with_key: Vec<&String> = ran.iter().filter(|line| line.contains(KEY)).collect();
    assert_eq!(with_key.len(), 1, "{ran:#?}");
    assert!(
        with_key[0].split_once('<').unwrap().1.contains(KEY),
        "only on stdin: {with_key:?}"
    );
    assert!(!format!("{events:?}").contains(KEY));
}

#[tokio::test]
async fn a_tunnel_that_does_not_start_is_removed_again() {
    let (events, ran) = run(setup(true, false), tunnel(false)).await;

    assert!(failure(&events).contains("Job failed."), "{events:?}");
    assert!(ran_any(&ran, "ip link delete dev oxwg0"), "{ran:#?}");
    assert!(ran_any(&ran, "rm -f /etc/wireguard/oxwg0.conf"), "{ran:#?}");
}

#[tokio::test]
async fn a_host_that_fails_the_checks_is_left_alone() {
    let answer = tunnel(true);
    let (events, ran) = run(setup(true, true), move |line, ran| {
        if line.starts_with("ip route show") {
            return (0, "10.210.0.0/16 dev eth1 proto kernel scope link\n".into());
        }
        answer(line, ran)
    })
    .await;

    assert!(failure(&events).contains("overlaps"), "{events:?}");
    assert!(!ran_any(&ran, "install "), "{ran:#?}");
    assert!(!ran_any(&ran, "systemctl start"), "{ran:#?}");
}

#[tokio::test]
async fn confirming_stops_the_timer_and_reverting_restores() {
    let (events, ran) = run(
        ConfirmWireguard {
            first_join: true,
            had_config: false,
        },
        tunnel(true),
    )
    .await;
    let () = report(&events);
    assert!(position(&ran, "stop openoxide-wg-rollback.timer") < position(&ran, "enable wg-quick@oxwg0"));

    let (events, ran) = run(RevertWireguard { restore: true }, tunnel(true)).await;
    let () = report(&events);
    assert!(position(&ran, "mv -f") < position(&ran, "systemctl start wg-quick"));
}

#[tokio::test]
async fn a_stack_is_scaled_only_when_its_app_is_deployed() {
    let scale = || ServiceLifecycle {
        target: LifecycleTarget::Scale {
            stack: "s".into(),
            replicas: 0,
        },
    };
    let (events, ran) = run(scale(), |line, _| match line.contains("stack services") {
        true => (0, "s_app\n".into()),
        false => (0, String::new()),
    })
    .await;
    assert_eq!(report::<LifecycleReport>(&events), LifecycleReport::Done);
    assert!(ran_any(&ran, "s_app=0"), "{ran:#?}");

    let (events, ran) = run(scale(), |_, _| (0, String::new())).await;
    assert_eq!(report::<LifecycleReport>(&events), LifecycleReport::NotDeployed);
    assert!(!ran_any(&ran, "service scale"), "{ran:#?}");
}

#[tokio::test]
async fn every_service_of_a_stack_is_restarted_in_place() {
    let task = ServiceLifecycle {
        target: LifecycleTarget::RestartStack { stack: "s".into() },
    };
    let (events, ran) = run(task, |line, _| match line.contains("stack services") {
        true => (0, "s_web\ns_db\n".into()),
        false => (0, String::new()),
    })
    .await;

    assert_eq!(report::<LifecycleReport>(&events), LifecycleReport::Done);
    assert_eq!(ran.iter().filter(|line| line.contains("service update")).count(), 2);
}

#[tokio::test]
async fn a_restart_on_a_deleted_network_recreates_and_restarts() {
    let task = ServiceLifecycle {
        target: LifecycleTarget::Compose {
            files: ComposeFiles {
                project: "shop".into(),
                file: "/srv/shop/docker-compose.yml".into(),
                env_path: "/srv/shop/.env".into(),
            },
            action: ComposeAction::Restart,
            recreate_secs: 100,
        },
    };
    let (events, ran) = run(task, |line, ran| {
        if line.contains(" restart") && !ran_any(ran, " restart") {
            return (
                1,
                "failed to set up container networking: network f1dfd4e77ca5 not found".into(),
            );
        }
        (0, String::new())
    })
    .await;

    assert_eq!(report::<LifecycleReport>(&events), LifecycleReport::Recreated);
    assert!(position(&ran, " up ") > position(&ran, " restart"));
    assert_eq!(ran.iter().filter(|line| line.contains(" restart")).count(), 2);
}
