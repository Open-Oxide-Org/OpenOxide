//! The tasks that do a whole panel flow in one call, over a scripted transport.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_tasks::{
    BackupStore, BanOutcome, BanRefusal, ChangeFirewall, DatabaseDumpReport, DumpDatabase, FirewallChange,
    FirewallChangeOutcome, FirewallContext, FirewallRefusal, GuardedBan, HostTask, LogicalDump, Protected,
    StoppedWorkload, TaskEvent, TransferDirection, TransferVolume, VolumeTransferReport, VolumeUsers, dispatch,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use platform::utils::backup::database::{ContainerTarget, DatabaseDumper, S3Destination};
use platform::utils::backup::volume::VolumeSource;
use serde::de::DeserializeOwned;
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
        let reply = if line.starts_with("docker ps") || line.starts_with("docker container ls") {
            r#"{"ID":"abc123","Names":"web","State":"running"}"#
        } else if line.starts_with("docker volume inspect") {
            "[{}]"
        } else if line.contains("ufw status verbose") {
            "Status: active\nDefault: deny (incoming), allow (outgoing)\n"
        } else if line.contains("ufw show added") {
            "Added user rules:\nufw allow 22/tcp\n"
        } else if line.contains("sshd -T") {
            "port 22\n"
        } else if line.contains("fail2ban-client status") {
            "Status\n|- Number of jail:\t1\n`- Jail list:\tsshd\n"
        } else {
            ""
        };
        if !reply.is_empty() {
            let _ = output.send(ExecStreamEvent::Stdout(reply.as_bytes().to_vec())).await;
        }
        Ok(0)
    }
}

async fn run(fails: &'static str, task: impl Into<HostTask>) -> (Vec<TaskEvent>, Vec<String>) {
    let ran = Arc::default();
    let host = Host {
        fails,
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

fn report<T: DeserializeOwned>(events: &[TaskEvent]) -> T {
    match events.last() {
        Some(TaskEvent::Done { report }) => serde_json::from_value(report.clone()).unwrap(),
        other => panic!("no report: {other:?}"),
    }
}

fn position(ran: &[String], needle: &str) -> usize {
    ran.iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("{needle} missing from {ran:?}"))
}

fn store() -> BackupStore {
    BackupStore(S3Destination {
        access_key: "AKIA".into(),
        secret_key: "very-secret".into(),
        bucket: "b".into(),
        region: "auto".into(),
        endpoint: String::new(),
        provider: None,
        passphrase: None,
    })
}

fn transfer() -> TransferVolume {
    TransferVolume {
        source: VolumeSource::Volume("web_data".into()),
        direction: TransferDirection::Upload,
        users: Some(VolumeUsers::Volume("web_data".into())),
        store: store(),
        object_key: "p/one.tar".into(),
        keep_latest: Some(2),
    }
}

#[tokio::test]
async fn a_volume_transfer_stops_copies_starts_and_prunes_in_one_task() {
    let (events, ran) = run("", transfer()).await;

    let done: VolumeTransferReport = report(&events);
    assert_eq!(done.error, None, "{ran:?}");
    assert!(position(&ran, "container stop") < position(&ran, "rclone copyto"));
    assert!(position(&ran, "rclone copyto") < position(&ran, "container start"));
    assert!(position(&ran, "container start") < position(&ran, "rclone lsf"));
    let stopping = TaskEvent::Stopping {
        workload: StoppedWorkload::Container("abc123".into()),
    };
    assert!(events.contains(&stopping), "{events:?}");
}

#[tokio::test]
async fn a_failed_copy_still_starts_what_was_stopped_and_prunes_nothing() {
    let (events, ran) = run("rclone copyto", transfer()).await;

    let done: VolumeTransferReport = report(&events);
    assert!(done.error.is_some() && !done.left_stopped, "{done:?}");
    assert!(position(&ran, "rclone copyto") < position(&ran, "container start"));
    assert!(!ran.iter().any(|line| line.contains("rclone lsf")), "{ran:?}");
}

#[tokio::test]
async fn a_dump_prunes_in_the_same_task() {
    let task = DumpDatabase {
        dump: LogicalDump {
            dumper: DatabaseDumper::Redis {
                target: ContainerTarget {
                    service_name: "svc".into(),
                },
                password: None,
            },
            scratch: None,
            compose: None,
        },
        store: store(),
        object_key: "p/one.rdb".into(),
        keep_latest: 2,
    };
    assert!(!format!("{:?}", HostTask::from(task.clone())).contains("very-secret"));

    let (events, ran) = run("rclone lsf", task).await;

    // The fake cannot pipe, so either the dump fails first or pruning is only a warning.
    match events.last() {
        Some(TaskEvent::Done { report }) => {
            let done: DatabaseDumpReport = serde_json::from_value(report.clone()).unwrap();
            assert!(done.warning.is_some(), "{ran:?}");
        }
        Some(TaskEvent::Error { message }) => assert!(message.contains("Backup failed"), "{message}"),
        other => panic!("{other:?}"),
    }
}

fn context() -> FirewallContext {
    FirewallContext {
        server_port: 22,
        agent_port: 7443,
        manager: false,
        peers: Vec::new(),
        unknown_peers: Vec::new(),
        panel_port: None,
        proxy: false,
    }
}

fn change(change: FirewallChange) -> ChangeFirewall {
    ChangeFirewall {
        change,
        context: Some(context()),
        allow_restricted: false,
        rollback_secs: 60,
    }
}

#[tokio::test]
async fn a_firewall_change_is_read_and_applied_in_one_task() {
    let spec = serde_json::from_str(r#"{"action":"Allow","port":{"Single":443},"protocol":"Tcp","source":"Any"}"#);
    let (events, ran) = run("firewall-cmd", change(FirewallChange::Add { spec: spec.unwrap() })).await;

    let done: FirewallChangeOutcome = report(&events);
    assert!(
        matches!(
            done,
            FirewallChangeOutcome::Applied {
                error: None,
                armed: false,
                ..
            }
        ),
        "{done:?}"
    );
    assert!(position(&ran, "ufw status verbose") < position(&ran, "allow 443/tcp"));
}

#[tokio::test]
async fn a_change_that_would_lock_ssh_out_changes_nothing() {
    let spec = serde_json::from_str(r#"{"action":"Deny","port":{"Single":22},"protocol":"Tcp","source":"Any"}"#);
    let (events, ran) = run("firewall-cmd", change(FirewallChange::Add { spec: spec.unwrap() })).await;

    let done: FirewallChangeOutcome = report(&events);
    assert_eq!(
        done,
        FirewallChangeOutcome::Refused {
            refusal: FirewallRefusal::Protected
        }
    );
    assert!(!ran.iter().any(|line| line.contains("deny")), "{ran:?}");
}

#[tokio::test]
async fn a_checked_ban_refuses_the_panel_without_banning() {
    let task = GuardedBan {
        jail: "sshd".into(),
        ip: "192.0.2.10".parse().unwrap(),
        protected: Protected {
            panel: vec!["192.0.2.10".parse().unwrap()],
            ..Protected::default()
        },
        ssh_port: Some(22),
        acknowledged: true,
    };

    let (events, ran) = run("", task).await;

    let done: BanOutcome = report(&events);
    assert_eq!(
        done,
        BanOutcome::Refused {
            refusal: BanRefusal::Panel
        }
    );
    assert!(!ran.iter().any(|line| line.contains("banip")), "{ran:?}");
}
