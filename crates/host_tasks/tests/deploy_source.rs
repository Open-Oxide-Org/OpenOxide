//! The source and stack steps of a deployment over a scripted transport.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use builder::{Build, BuildStrategy};
use host_tasks::{
    AppSource, BuildApplication, BuildRecipe, Checkout, ComposeInput, ComposeRelease, HostTask, PatchFile, PatchKind,
    PrepareCompose, RemovePreviousStack, RepositoryKey, Secret, TaskEvent, dispatch,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug)]
enum Behaviour {
    /// Every command succeeds, and nothing is a symbolic link or a checkout yet.
    Fresh,
    /// `git clone` prints one line and then never answers.
    StalledClone,
}

#[derive(Debug)]
struct Host {
    behaviour: Behaviour,
    ran: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl AgentTransport for Host {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let line = format!("{} {}", request.program, request.args.join(" "));
        self.ran.lock().unwrap().push(line.clone());
        if matches!(self.behaviour, Behaviour::StalledClone) && line.contains(" clone ") {
            let _ = output.send(ExecStreamEvent::Stderr(b"Cloning...\n".to_vec())).await;
            std::future::pending::<()>().await;
        }
        // `test` answers "no".
        Ok(if request.program == "test" { 1 } else { 0 })
    }
}

async fn run(behaviour: Behaviour, task: impl Into<HostTask>) -> (Vec<TaskEvent>, Vec<String>) {
    let ran = Arc::default();
    let host = Host {
        behaviour,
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

fn checkout(patches: Vec<PatchFile>) -> Checkout {
    Checkout {
        dir: "/opt/openoxide/apps/7".into(),
        url: Secret::new("https://git.example.com/web.git"),
        branch: "main".into(),
        submodules: false,
        auth: Some(RepositoryKey::Token {
            token: Secret::new("bot:git-s3cret"),
        }),
        revision: None,
        keep_replaced: false,
        written_before: Vec::new(),
        patches,
    }
}

fn build() -> BuildApplication {
    BuildApplication {
        source: AppSource::Git {
            checkout: checkout(Vec::new()),
        },
        recipe: BuildRecipe(Build {
            source_dir: "/opt/openoxide/apps/7".into(),
            image: "openoxide-svc-7:1".into(),
            strategy: BuildStrategy::Nixpacks,
            variables: vec![("API_KEY".into(), "env-s3cret".into())],
            install_command: None,
            build_command: None,
            start_command: None,
        }),
        builder: "Nixpacks".into(),
        notes: Vec::new(),
    }
}

fn position(ran: &[String], needle: &str) -> usize {
    ran.iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no {needle}: {ran:#?}"))
}

#[tokio::test(start_paused = true)]
async fn the_source_is_fetched_before_it_is_built() {
    let (events, ran) = run(Behaviour::Fresh, build()).await;

    assert!(matches!(events.last(), Some(TaskEvent::Done { .. })), "{events:?}");
    assert!(events.contains(&TaskEvent::Step {
        message: "Building image openoxide-svc-7:1 with Nixpacks".into()
    }));
    assert!(position(&ran, " clone ") < position(&ran, "nixpacks build"));
}

#[tokio::test(start_paused = true)]
async fn a_clone_that_goes_quiet_is_stopped_instead_of_holding_the_deployment() {
    let (events, ran) = run(Behaviour::StalledClone, build()).await;

    let Some(TaskEvent::Error { message }) = events.last() else {
        panic!("{events:?}");
    };
    assert!(message.starts_with("git clone failed"), "{message}");
    assert!(!ran.iter().any(|line| line.contains("nixpacks")), "{ran:#?}");
}

#[tokio::test(start_paused = true)]
async fn a_patched_compose_release_reports_no_secret_and_writes_after_the_checkout() {
    let release = ComposeRelease {
        dir: "/opt/openoxide/compose/7".into(),
        env_path: "/opt/openoxide/compose/7/.env".into(),
        env: Secret::new("KEY=env-s3cret"),
        file: "/opt/openoxide/apps/7/docker-compose.yml".into(),
        input: ComposeInput::Git {
            checkout: checkout(vec![PatchFile {
                id: Some(3),
                path: "config/app.ini".into(),
                operation: PatchKind::Create,
                content: Some(Secret::new("password=patch-s3cret")),
                base_blob: None,
            }]),
        },
        configs: Vec::new(),
    };

    let (events, ran) = run(
        Behaviour::Fresh,
        PrepareCompose {
            release: release.clone(),
        },
    )
    .await;

    assert!(matches!(events.last(), Some(TaskEvent::Done { .. })), "{events:?}");
    assert!(position(&ran, " clone ") < position(&ran, "config/app.ini"));
    let printed = format!("{:?} {events:?}", HostTask::from(PrepareCompose { release }));
    assert!(!printed.contains("s3cret"), "{printed}");
}

#[tokio::test(start_paused = true)]
async fn a_host_with_no_leftover_stack_removes_nothing() {
    let task = RemovePreviousStack {
        stack: "openoxide-7".into(),
    };
    let (events, ran) = run(Behaviour::Fresh, task).await;

    assert!(matches!(events.last(), Some(TaskEvent::Done { .. })), "{events:?}");
    assert!(!ran.iter().any(|line| line.contains("stack rm")), "{ran:#?}");
}
