//! The one-task application deployment over a scripted transport that answers as Docker would.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{
    AppSource, ApplicationBuild, ApplicationRollout, BuildRecipe, ContainerSpec, DeployApplication,
    DeployApplicationReport, HostTask, ImageSource, ManifestRead, NetworkOutcome, ProxyCheck, ProxyRuntimeCheck,
    RegistrySignIn, ReleaseProbe, RouteOutcome, RoutePublication, RuntimeOptions, Secret, TaskEvent, dispatch,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use tokio::sync::mpsc;

/// The container `web` is running; `state` is what a new one reports, `proxy` the proxy's status.
#[derive(Debug)]
struct Docker {
    state: &'static str,
    proxy: &'static str,
    ran: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl AgentTransport for Docker {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let line = format!("{} {}", request.program, request.args.join(" "));
        self.ran.lock().unwrap().push(line.clone());
        let text = if line.contains(".Mounts") {
            self.proxy
        } else if line.contains("State.Status") {
            self.state
        } else if line.contains("{{.Image}}") {
            "sha256:abc\n"
        } else if line.contains("name=^/web$") {
            "web"
        } else if line.contains("package.json") {
            r#"{"name":"web"}"#
        } else {
            ""
        };
        let _ = output.send(ExecStreamEvent::Stdout(text.as_bytes().to_vec())).await;
        Ok(0)
    }
}

const RUNNING_PROXY: &str = "running\n/var/lib/openoxide/traefik /etc/traefik\n";

fn task() -> DeployApplication {
    DeployApplication {
        build: None,
        registry: Some(RegistrySignIn {
            host: "registry.example.com".into(),
            username: "bot".into(),
            password: Secret::new("registry-s3cret"),
        }),
        rollout: ApplicationRollout {
            container: ContainerSpec {
                name: "web".into(),
                service_id: 7,
                image: "nginx:1.27".into(),
                env: BTreeMap::from([("API_KEY".into(), "env-s3cret".into())]),
                publish: None,
                network: Some("openoxide-network".into()),
                mount: None,
                entrypoint: None,
                command: Vec::new(),
                memory: None,
                cpus: None,
                options: RuntimeOptions::default(),
            },
            source: ImageSource::Pulled,
            proxy_network: "openoxide-network".into(),
            ready_cap_secs: 600,
            restore_secs: 30,
        },
        release: ReleaseProbe {
            image_id: true,
            ..ReleaseProbe::default()
        },
        routes: Some(RoutePublication {
            networks: vec!["openoxide-network".into()],
            dir: "/var/lib/openoxide/traefik/dynamic".into(),
            file: "web.yml".into(),
            config: Some(Secret::new("users: route-s3cret")),
            proxy: Some(ProxyCheck {
                runtime: ProxyRuntimeCheck::Container {
                    name: "openoxide-traefik".into(),
                    mount_source: "/var/lib/openoxide/traefik".into(),
                    mount_target: "/etc/traefik".into(),
                },
                config_path: "/var/lib/openoxide/traefik/traefik.yml".into(),
                stale_configs: Vec::new(),
            }),
        }),
    }
}

async fn run(state: &'static str, proxy: &'static str, task: DeployApplication) -> (Vec<TaskEvent>, Vec<String>) {
    let ran = Arc::default();
    let docker = Docker {
        state,
        proxy,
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

fn report(events: &[TaskEvent]) -> DeployApplicationReport {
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

#[tokio::test(start_paused = true)]
async fn one_task_pulls_rolls_out_connects_and_routes() {
    let (events, ran) = run("running|0|healthy", RUNNING_PROXY, task()).await;

    let report = report(&events);
    assert_eq!(report.image, "nginx:1.27");
    assert_eq!(report.image_id.as_deref(), Some("sha256:abc"));
    assert_eq!(report.route, RouteOutcome::Written);
    assert_eq!(report.proxy_attention, None);
    assert_eq!(
        report.networks,
        [NetworkOutcome {
            network: "openoxide-network".into(),
            error: None
        }]
    );
    assert!(position(&ran, "login") < position(&ran, "pull nginx:1.27"));
    assert!(position(&ran, "pull nginx:1.27") < position(&ran, "rename web web-previous"));
    assert!(position(&ran, "rename web web-previous") < position(&ran, "network connect openoxide-network web"));
    assert!(position(&ran, "network connect") < position(&ran, "web.yml"));
    assert!(
        events.contains(&TaskEvent::Progress { completed: 3, total: 3 }),
        "{events:?}"
    );
    let printed = format!("{:?} {events:?}", HostTask::from(task()));
    assert!(!printed.contains("s3cret"), "{printed}");
}

#[tokio::test(start_paused = true)]
async fn a_release_that_fails_writes_no_route() {
    let (events, ran) = run("exited|0|", RUNNING_PROXY, task()).await;

    assert!(matches!(events.last(), Some(TaskEvent::Error { .. })), "{events:?}");
    assert!(
        !ran.iter()
            .any(|line| line.contains("network connect") || line.contains("web.yml")),
        "{ran:#?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_stopped_proxy_is_reported_and_does_not_fail_the_deployment() {
    let (events, _) = run("running|0|healthy", "exited\n", task()).await;

    assert_eq!(
        report(&events).proxy_attention.as_deref(),
        Some("The proxy is not running")
    );
}

#[tokio::test(start_paused = true)]
async fn an_uploaded_source_is_built_before_it_is_rolled_out() {
    let mut task = task();
    task.registry = None;
    task.routes = None;
    task.rollout.source = ImageSource::Built;
    task.build = Some(ApplicationBuild {
        source: AppSource::Archive {
            dir: "/srv/web".into(),
            archive: "/srv/web.upload.tar.gz".into(),
        },
        recipe: BuildRecipe(
            serde_json::from_str(
                r#"{"source_dir":"/srv/web","image":"nginx:1.27","strategy":{"dockerfile":{"dockerfile":"Dockerfile","context":".","target":null}},"variables":[],"install_command":null,"build_command":null,"start_command":null}"#,
            )
            .unwrap(),
        ),
        builder: "Dockerfile".into(),
        notes: Vec::new(),
    });
    task.release = ReleaseProbe {
        manifests: Some(ManifestRead {
            dir: "/srv/web".into(),
            names: vec!["package.json".into()],
            max_bytes: 1024,
        }),
        ..ReleaseProbe::default()
    };

    let (events, ran) = run("running|0|healthy", RUNNING_PROXY, task).await;

    let report = report(&events);
    assert_eq!(report.route, RouteOutcome::Unchanged);
    assert_eq!(
        report.manifests,
        [("package.json".to_string(), r#"{"name":"web"}"#.to_string())]
    );
    assert!(position(&ran, "tar") < position(&ran, " build "));
    assert!(position(&ran, " build ") < position(&ran, "rename web web-previous"));
}
