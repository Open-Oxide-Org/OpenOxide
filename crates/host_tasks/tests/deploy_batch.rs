//! Route publication, the compose release and service removal, each as one task over a scripted
//! transport that answers as Docker would.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{
    ComposeFiles, ComposeInput, ComposePrevious, ComposeRelease, ComposeStage, DeployCompose, HostTask,
    PreviousPatches, ProxyCheck, ProxyRuntimeCheck, PublishRoutes, PublishRoutesReport, RemoveService,
    RemoveServiceReport, RoutePlan, RoutePublication, RouteTargets, RouteUpstream, Secret, ServiceRemoval, TaskEvent,
    Workload, dispatch,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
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

fn position(ran: &[String], needle: &str) -> usize {
    ran.iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no {needle}: {ran:#?}"))
}

fn ran_any(ran: &[String], needle: &str) -> bool {
    ran.iter().any(|line| line.contains(needle))
}

const WEB: &str = r#"{"Name":"shop-web-1","Service":"web","State":"running","Health":"","ExitCode":0,"Image":"nginx"}"#;

fn compose_routes(service: &str) -> RoutePlan {
    RoutePlan {
        publication: RoutePublication {
            networks: vec!["openoxide-network".into()],
            dir: "/traefik/dynamic".into(),
            file: "shop.yml".into(),
            config: Some(Secret::new(
                "url: http://upstream-1.openoxide.invalid:80 # route-s3cret",
            )),
            proxy: Some(ProxyCheck {
                runtime: ProxyRuntimeCheck::Container {
                    name: "openoxide-traefik".into(),
                    mount_source: "/traefik".into(),
                    mount_target: "/etc/traefik".into(),
                },
                config_path: "/traefik/traefik.yml".into(),
                stale_configs: Vec::new(),
            }),
        },
        targets: RouteTargets::Compose {
            files: ComposeFiles {
                project: "shop".into(),
                file: "/srv/shop/docker-compose.yml".into(),
                env_path: "/srv/shop/.env".into(),
            },
            upstreams: vec![RouteUpstream {
                placeholder: "upstream-1.openoxide.invalid".into(),
                service: Some(service.into()),
            }],
        },
        bridge: Some("openoxide-network".into()),
        attach: None,
    }
}

fn docker(line: &str) -> (i32, String) {
    let text = if line.contains(".Mounts") {
        "running\n/traefik /etc/traefik\n"
    } else if line.contains("compose") && line.contains(" ps ") {
        WEB
    } else {
        ""
    };
    (0, text.to_string())
}

#[tokio::test(start_paused = true)]
async fn publishing_names_the_resolved_container_in_the_route() {
    let task = PublishRoutes {
        plan: compose_routes("web"),
    };
    let printed = format!("{task:?}");
    let (events, ran) = run(task, |line, _| docker(line)).await;

    assert!(matches!(report(&events), PublishRoutesReport::Published { .. }));
    assert!(position(&ran, "network connect openoxide-network shop-web-1") < position(&ran, "http://shop-web-1:80"));
    assert!(!format!("{printed} {events:?}").contains("s3cret"));
}

#[tokio::test(start_paused = true)]
async fn a_domain_without_a_container_is_left_to_the_panel_unwritten() {
    let task = PublishRoutes {
        plan: compose_routes("api"),
    };
    let (events, ran) = run(task, |line, _| docker(line)).await;

    assert!(matches!(report(&events), PublishRoutesReport::NeedsPanel { .. }));
    assert!(!ran_any(&ran, "route-s3cret"), "{ran:#?}");
}

fn compose_release() -> DeployCompose {
    DeployCompose {
        registry: None,
        release: ComposeRelease {
            dir: "/srv/shop".into(),
            env_path: "/srv/shop/.env".into(),
            env: Secret::new("KEY=env-s3cret"),
            file: "/srv/shop/docker-compose.yml".into(),
            input: ComposeInput::Raw {
                yaml: Secret::new("services: {new: {}}"),
            },
            configs: Vec::new(),
        },
        project: "shop".into(),
        previous_patches: PreviousPatches::default(),
        custom: Vec::new(),
        pull: true,
        ready_cap_secs: 600,
        routes: None,
    }
}

/// The project is up on `old`; `up` fails as long as `failures` have not been used up.
fn compose_host(line: &str, ran: &[String], failures: usize) -> (i32, String) {
    if line.contains("compose") && line.contains(" up ") {
        let before = ran.iter().filter(|line| line.contains(" up ")).count();
        return match before < failures {
            true => (1, "no such image".to_string()),
            false => (0, String::new()),
        };
    }
    if line.starts_with("dd if=") {
        let text = if line.contains(".env ") {
            "KEY=old"
        } else {
            "services: {old: {}}"
        };
        return (0, text.to_string());
    }
    docker(line)
}

fn stages(events: &[TaskEvent]) -> Vec<&ComposeStage> {
    events
        .iter()
        .filter_map(|event| match event {
            TaskEvent::Compose { stage } => Some(stage),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_release_snapshots_before_it_writes_and_settles_once_up() {
    let (events, ran) = run(compose_release(), |line, ran| compose_host(line, ran, 0)).await;

    assert!(
        matches!(events.last(), Some(TaskEvent::Done { .. })),
        "{events:?} {ran:#?}"
    );
    assert!(
        matches!(
            stages(&events).as_slice(),
            [
                ComposeStage::Previous {
                    previous: ComposePrevious::Healthy { .. }
                },
                ComposeStage::Starting,
                ComposeStage::Settled
            ]
        ),
        "{events:?} {ran:#?}"
    );
    assert!(position(&ran, "services: {new: {}}") < position(&ran, " up "));
    assert!(!format!("{events:?}").contains("s3cret"), "{events:?}");
}

#[tokio::test(start_paused = true)]
async fn a_release_that_does_not_come_up_is_replaced_by_the_previous_one() {
    let (events, ran) = run(compose_release(), |line, ran| compose_host(line, ran, 1)).await;

    let Some(TaskEvent::Error { message }) = events.last() else {
        panic!("{events:?}");
    };
    assert!(
        message.contains("the previous version was restored"),
        "{message} {ran:#?}"
    );
    let restored = ran
        .iter()
        .rposition(|line| line.contains("services: {old: {}}"))
        .unwrap();
    assert!(position(&ran, " up ") < restored);
    let second = ran.iter().rposition(|line| line.contains(" up ")).unwrap();
    assert!(restored < second && !ran[second].contains("--pull"), "{ran:#?}");
    assert!(matches!(stages(&events).last(), Some(ComposeStage::Settled)));
}

fn removal() -> ServiceRemoval {
    ServiceRemoval {
        workload: Some(Workload::Containers {
            names: vec!["openoxide-svc-1".into()],
            volumes: true,
        }),
        images: Some("openoxide-svc-1".into()),
        dirs: vec!["/opt/openoxide/apps/1".into()],
        ..ServiceRemoval::default()
    }
}

#[tokio::test(start_paused = true)]
async fn a_removal_takes_the_container_then_what_it_left() {
    let task = RemoveService { removal: removal() };
    let (events, ran) = run(task, |_, _| (0, String::new())).await;

    assert_eq!(report::<RemoveServiceReport>(&events), RemoveServiceReport::default());
    assert!(position(&ran, "openoxide-svc-1") < position(&ran, "/opt/openoxide/apps/1"));
}

#[tokio::test(start_paused = true)]
async fn a_workload_that_stays_fails_the_removal_and_keeps_the_files() {
    let task = RemoveService { removal: removal() };
    let (events, ran) = run(task, |line, _| {
        match line.starts_with("docker") && line.contains(" rm ") {
            true => (1, "permission denied".to_string()),
            false => (0, String::new()),
        }
    })
    .await;

    assert!(
        matches!(events.last(), Some(TaskEvent::Error { .. })),
        "{events:?} {ran:#?}"
    );
    assert!(!ran_any(&ran, "/opt/openoxide/apps/1"), "{ran:#?}");
}
