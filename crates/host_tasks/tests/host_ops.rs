//! The backup, package, firewall and diagnostics tasks over a scripted transport.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{
    ArmFirewall, BackupStore, CollectDiagnostics, FirewallBackendKind, HostDiagnostics, HostTask, NamePattern,
    PackageChange, PackageLaunch, PlanPackageChange, ProtectedMatch, StartPackageUnit, TaskEvent, dispatch,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use platform::utils::backup::database::S3Destination;
use tokio::sync::mpsc;

/// Succeeds at everything except commands containing `fails`.
#[derive(Debug)]
struct Host {
    fails: &'static str,
    ran: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl AgentTransport for Host {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let line = format!("{} {}", request.program, request.args.join(" "));
        self.ran.lock().unwrap().push(line.clone());
        if !self.fails.is_empty() && line.contains(self.fails) {
            let _ = output.send(ExecStreamEvent::Stderr(b"refused".to_vec())).await;
            return Ok(1);
        }
        if line.contains("os-release") {
            let _ = output.send(ExecStreamEvent::Stdout(b"ID=debian\n".to_vec())).await;
        }
        Ok(0)
    }
}

async fn run(fails: &'static str, task: impl Into<HostTask>) -> (TaskEvent, Vec<String>) {
    let ran = Arc::default();
    let host = Host {
        fails,
        ran: Arc::clone(&ran),
    };
    let executor = CommandExecutor::Agent(AgentExecutor::new(Arc::new(host)));
    let (events, mut received) = mpsc::unbounded_channel();
    dispatch(task.into(), &executor, &events).await;
    drop(events);
    let mut last = None;
    while let Some(event) = received.recv().await {
        last = Some(event);
    }
    let ran = ran.lock().unwrap().clone();
    (last.unwrap(), ran)
}

#[test]
fn a_backup_store_never_prints_its_keys() {
    let store = BackupStore(S3Destination {
        access_key: "AKIA-visible".into(),
        secret_key: "very-secret".into(),
        bucket: "b".into(),
        region: "r".into(),
        endpoint: "e".into(),
        provider: None,
        passphrase: Some("phrase".into()),
    });
    let task = HostTask::from(host_tasks::DiscardBackup {
        store,
        object_key: "a/b.tar".into(),
    });

    let shown = format!("{task:?}");

    assert!(!shown.contains("very-secret") && !shown.contains("phrase"), "{shown}");
}

#[tokio::test]
async fn a_package_unit_runs_without_stdbuf() {
    let task = StartPackageUnit {
        unit: "openoxide-package-1".into(),
        log_dir: "/var/log/openoxide".into(),
        launch: PackageLaunch {
            program: "apt-get".into(),
            args: vec!["update".into()],
            env: vec![("DEBIAN_FRONTEND".into(), "noninteractive".into())],
        },
    };

    let (event, ran) = run("", task).await;

    assert!(matches!(event, TaskEvent::Done { .. }), "{event:?}");
    let unit = ran.iter().find(|line| line.contains("apt-get")).unwrap();
    assert!(unit.contains("DEBIAN_FRONTEND=noninteractive"), "{unit}");
    assert!(!ran.iter().any(|line| line.contains("stdbuf")), "{ran:?}");
}

#[tokio::test]
async fn a_protected_package_is_never_planned_for_removal() {
    let task = PlanPackageChange {
        change: PackageChange::Remove,
        packages: vec!["openssh-server".into()],
        protected: vec![ProtectedMatch {
            pattern: NamePattern::Prefix("openssh".into()),
            group: "SSH and TLS".into(),
        }],
    };

    let (event, ran) = run("ostree-booted", task).await;

    let TaskEvent::Error { message } = event else {
        panic!("planned: {event:?}");
    };
    assert!(message.contains("protected"), "{message} {ran:?}");
    assert!(!ran.iter().any(|line| line.contains("remove")), "{ran:?}");
}

#[tokio::test]
async fn a_firewall_is_not_turned_on_without_its_rollback_timer() {
    let task = ArmFirewall {
        backend: FirewallBackendKind::Ufw,
        zone: String::new(),
        open: Vec::new(),
        has_rules: false,
        rollback_secs: 60,
    };

    let (event, ran) = run("systemd-run", task).await;

    let TaskEvent::Error { message } = event else {
        panic!("armed: {event:?}");
    };
    assert!(message.contains("left off"), "{message}");
    assert!(!ran.iter().any(|line| line.contains("ufw --force enable")), "{ran:?}");
}

#[tokio::test]
async fn one_failing_probe_does_not_lose_the_rest_of_the_diagnostics() {
    let (event, _) = run("free", CollectDiagnostics {}).await;

    let TaskEvent::Done { report } = event else {
        panic!("no report: {event:?}");
    };
    let report: HostDiagnostics = serde_json::from_value(report).unwrap();
    assert!(matches!(report.memory, host_tasks::DiagnosticSection::Failed { .. }));
    assert!(matches!(report.disk, host_tasks::DiagnosticSection::Read { .. }));
}
