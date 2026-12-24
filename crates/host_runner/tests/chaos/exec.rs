use crate::harness::*;
use crate::panel::{children_of, parts, upload_messages};
use agent_grpc::client::Client;
use agent_grpc::v1::*;
use std::time::{Duration, Instant};

pub struct Terminal {
    tx: tokio::sync::mpsc::Sender<ShellMessage>,
    pub stream: tonic::Streaming<ShellMessage>,
    pub seen: Vec<u8>,
}

impl Terminal {
    pub async fn open(mut client: Client) -> Result<Terminal, tonic::Status> {
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let open = ShellOpen {
            shell: "sh".into(),
            cols: 80,
            rows: 24,
            host: true,
            ..Default::default()
        };
        tx.send(ShellMessage {
            payload: Some(shell_message::Payload::Open(open)),
        })
        .await
        .unwrap();
        let stream = client
            .shell(tokio_stream::wrappers::ReceiverStream::new(rx))
            .await?
            .into_inner();
        Ok(Terminal {
            tx,
            stream,
            seen: Vec::new(),
        })
    }

    pub async fn send(&self, data: &[u8]) {
        let input = shell_message::Payload::Input(ShellInput { data: data.to_vec() });
        self.tx.send(ShellMessage { payload: Some(input) }).await.unwrap();
    }

    pub async fn resize(&self, cols: u32) {
        let resize = shell_message::Payload::Resize(ShellResize { cols, rows: 30 });
        let _ = self.tx.send(ShellMessage { payload: Some(resize) }).await;
    }

    /// Reads until the output contains `marker` or the shell ends.
    pub async fn read_until(&mut self, marker: &str) -> bool {
        let found = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if String::from_utf8_lossy(&self.seen).contains(marker) {
                    return true;
                }
                match self.stream.message().await {
                    Ok(Some(ShellMessage {
                        payload: Some(shell_message::Payload::Stdout(out)),
                    })) => self.seen.extend(out.data),
                    Ok(Some(ShellMessage {
                        payload: Some(shell_message::Payload::Exit(_)),
                    })) => {
                        self.seen.extend(b"<exit>");
                        return String::from_utf8_lossy(&self.seen).contains(marker);
                    }
                    Ok(Some(_)) => {}
                    _ => return false,
                }
            }
        })
        .await;
        found.unwrap_or(false)
    }
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn e1_big_paste() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        // Short lines: canonical mode would cap one at 4096 bytes.
        let text: Vec<u8> = (0..8000)
            .flat_map(|i| format!("{i:05} {}\n", "x".repeat(56)).into_bytes())
            .collect();
        for chunk in [text.len(), 4096] {
            let mut terminal = Terminal::open(daemon.client().await).await.unwrap();
            terminal
                .send(b"stty raw -echo; echo RE\"\"ADY; head -c 504000 > /tmp/work/x; echo DO\"\"NE\n")
                .await;
            assert!(terminal.read_until("READY").await);
            let paste = &text[..504000];
            for piece in paste.chunks(chunk) {
                terminal.send(piece).await;
            }
            assert!(
                terminal.read_until("DONE").await,
                "[E1] paste in {chunk} byte pieces did not arrive"
            );
            assert_eq!(std::fs::read("/tmp/work/x").unwrap(), paste);
        }
        let busy = Terminal::open(daemon.client().await).await.unwrap();
        let mut other = Terminal::open(daemon.client().await).await.unwrap();
        busy.send(b"sleep 30\n").await;
        for piece in text.chunks(4096).take(8) {
            busy.send(piece).await;
        }
        other.send(b"echo al\"\"ive\n").await;
        assert!(other.read_until("alive").await, "[E1] other shell stalled");
        drop(busy);
        drop(other);
        note("E1", "paste byte-identical");
        probe.finish("E1");
        daemon.quiesce("E1").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn e2_descendants_holding_the_pipes() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        for mode in ["group-hold", "escape-hold"] {
            let mut slowest = Duration::ZERO;
            let mut client = daemon.client().await;
            for _ in 0..5 {
                let started = Instant::now();
                let result = tokio::time::timeout(
                    Duration::from_secs(10),
                    run(&mut client, exec(&format!("docker run {mode}"), 2)),
                )
                .await;
                slowest = slowest.max(started.elapsed());
                assert!(result.is_ok(), "[E2] B2: {mode} never returns");
            }
            note("E2", format!("{mode}: slowest return {slowest:?}"));
            assert!(slowest < Duration::from_secs(4), "[E2] B2: {mode} took {slowest:?}");
            // Cancellation rather than timeout.
            let stream = client.exec_task(exec(&format!("docker run {mode}"), 60)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            drop(stream);
        }
        probe.finish("E2");
        daemon.quiesce("E2").await;
    });
}

fn pts_holders(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .filter(|t| t.to_string_lossy().contains("ptmx") || t.to_string_lossy().contains("/dev/pts"))
        .count()
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn e3_pty_churn() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let mut execs = Vec::new();
        for round in 0..10 {
            let mut set = tokio::task::JoinSet::new();
            for i in 0..20 {
                let client = daemon.client().await;
                set.spawn(async move {
                    let mut terminal = Terminal::open(client).await.unwrap();
                    match i % 4 {
                        0 => {
                            terminal.send(b"exit\n").await;
                            terminal.read_until("<exit>").await;
                        }
                        1 => {}
                        2 => {
                            terminal
                                .send(b"setsid nohup sleep 60 >/dev/null 2>&1 & echo st\"\"arted\n")
                                .await;
                            terminal.read_until("started").await;
                        }
                        _ => {
                            for cols in 0..100 {
                                terminal.resize(80 + cols).await;
                            }
                        }
                    }
                });
            }
            let mut client = daemon.client().await;
            execs.push(tokio::spawn(async move {
                client.exec_task(exec(&format!("docker run mark e3-{round}"), 60)).await
            }));
            while set.join_next().await.is_some() {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let leaked: usize = std::fs::read_dir("/tmp/work/pids")
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path()).ok()?.trim().parse::<u32>().ok())
            .map(pts_holders)
            .sum();
        note("E3", format!("pty descriptors inside exec children: {leaked}"));
        drop(execs);
        let latency = probe.report("E3");
        daemon.quiesce("E3").await;
        assert!(latency, "[E3] latency gate");
        assert_eq!(leaked, 0, "[E3] B26: exec children inherit terminals");
        assert_eq!(pts_holders(daemon.pid), 0);
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn e5_output_and_binary_stdin() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let mut client = daemon.client().await;
        let (out, err, exit, error) = run(&mut client, exec("docker run flood 50", 60)).await.unwrap();
        note(
            "E5",
            format!("flood: out={} err={} exit={exit} {error}", out.len(), err.len()),
        );
        assert_eq!((out.len(), err.len(), exit), (50 << 20, 50 << 20, 0));
        let data: Vec<u8> = (0..1_048_576u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        let request = ExecTaskRequest {
            stdin: data.clone(),
            ..exec("dd of=/tmp/work/b status=none", 20)
        };
        let result = run(&mut client, request).await.unwrap();
        let written = std::fs::read("/tmp/work/b").unwrap_or_default();
        note(
            "E5",
            format!(
                "binary stdin: sent {} got {} bytes, exit={} {}",
                data.len(),
                written.len(),
                result.2,
                result.3
            ),
        );
        daemon.healthy("E5");
        assert!(written == data, "[E5] B10: binary stdin corrupted");
        daemon.quiesce("E5").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn e6_thread_exhaustion() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let mut client = daemon.client().await;
        let mut held = Vec::new();
        for i in 0..200 {
            held.push(client.exec_task(exec(&format!("docker run mark e6-{i}"), 120)).await);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut slowest = Duration::ZERO;
        for _ in 0..20 {
            let started = Instant::now();
            history(&mut client).await.unwrap();
            slowest = slowest.max(started.elapsed());
        }
        let v = daemon.vitals();
        note(
            "E6a",
            format!(
                "200 execs: threads={} rss={}kB slowest history={slowest:?} children={}",
                v.threads,
                v.rss_kb,
                children_of(daemon.pid).len()
            ),
        );
        drop(held);
        probe.finish("E6a");
        assert!(
            wait_until(Duration::from_secs(20), || children_of(daemon.pid).is_empty()).await,
            "[E6a] children survived cancel"
        );
        daemon.healthy("E6a");
        drop(daemon);

        // The limit counts every task of this user inside the sandbox.
        for headroom in [2, 6, 30] {
            let tasks: usize = std::fs::read_dir("/proc")
                .unwrap()
                .flatten()
                .filter_map(|e| std::fs::read_dir(e.path().join("task")).ok().map(Iterator::count))
                .sum();
            // The user namespace counts its own tasks from here.
            let limit = tasks + headroom + 8;
            let mut daemon = Daemon::start(Options {
                prlimit: vec![format!("--nproc={limit}")],
                ..Default::default()
            })
            .await;
            let mut client = daemon.client().await;
            let mut held = Vec::new();
            let mut refused = None;
            for i in 0..60 {
                let request = ExecTaskRequest {
                    command_id: format!("cmd-{i}"),
                    ..exec(&format!("docker run mark x{i}"), 120)
                };
                match client.exec_task(request.clone()).await {
                    Ok(response) => {
                        let mut stream = response.into_inner();
                        let first = tokio::time::timeout(Duration::from_millis(100), stream.message()).await;
                        if let Ok(Ok(Some(frame))) = first
                            && !frame.error.is_empty()
                        {
                            refused = Some((request, frame.error));
                            break;
                        }
                        held.push(stream);
                    }
                    Err(status) => {
                        refused = Some((request, format!("{:?} {}", status.code(), status.message())));
                        break;
                    }
                }
                if !daemon.alive() {
                    break;
                }
            }
            let terminal = Terminal::open(daemon.client().await)
                .await
                .map(drop)
                .map_err(|e| e.code());
            let alive = daemon.alive();
            note(
                "E6b",
                format!(
                    "nproc={limit}: accepted={} refused={:?} shell={terminal:?} alive={alive}",
                    held.len(),
                    refused.as_ref().map(|r| &r.1)
                ),
            );
            assert!(
                alive,
                "[E6b] B4: daemon died under thread exhaustion: {}",
                daemon.stderr()
            );
            drop(held);
            tokio::time::sleep(Duration::from_secs(3)).await;
            if let Some((request, _)) = refused {
                let retried = client
                    .exec_task(ExecTaskRequest {
                        command: "test -e /".into(),
                        ..request
                    })
                    .await;
                let code = retried.map(|_| tonic::Code::Ok).unwrap_or_else(|e| e.code());
                note("E6b", format!("retry of the refused command id: {code:?}"));
                assert_ne!(
                    code,
                    tonic::Code::AlreadyExists,
                    "[E6b] B23: a command that never ran is remembered"
                );
            }
            daemon.healthy("E6b");
        }
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn e7_sigterm_under_load() {
    scenario(async {
        for hang in [false, true] {
            let fake = crate::fake_docker::FakeDocker::start(10);
            let mut daemon = Daemon::start(Options::default()).await;
            if hang {
                use crate::fake_docker::{Fault, Route};
                for route in [Route::List, Route::Inspect, Route::OneShot] {
                    fake.fault(route, Fault::Hang);
                }
            }
            let mut client = daemon.client().await;
            let mut execs = Vec::new();
            for i in 0..10 {
                execs.push(
                    client
                        .exec_task(exec(&format!("docker run mark t{i}"), 120))
                        .await
                        .unwrap(),
                );
            }
            let mut shells = Vec::new();
            for _ in 0..5 {
                shells.push(Terminal::open(daemon.client().await).await.unwrap());
            }
            let (tx, rx) = tokio::sync::mpsc::channel(4);
            let mut uploader = daemon.client().await;
            let upload = tokio::spawn(async move {
                uploader
                    .upload_file(tokio_stream::wrappers::ReceiverStream::new(rx))
                    .await
            });
            for message in upload_messages("/var/lib/openoxide/t.bin", &[1u8; 1 << 18], 1 << 20, String::new()) {
                tx.send(message).await.unwrap();
            }
            let mut calls = Vec::new();
            for _ in 0..12 {
                let mut client = daemon.client().await;
                calls.push(tokio::spawn(async move {
                    client.get_server_metrics(GetMetricsRequest::default()).await
                }));
            }
            tokio::time::sleep(Duration::from_millis(600)).await;
            let (took, status) = daemon.terminate();
            note("E7", format!("hang={hang}: exit {status:?} after {took:?}"));
            assert!(
                status.is_some_and(|s| s.success()) && took < Duration::from_secs(5),
                "[E7] B14: SIGTERM took {took:?}"
            );
            upload.abort();
            let db = rusqlite::Connection::open(format!("{DATA}/metrics.sqlite")).unwrap();
            let check: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
            assert_eq!(check, "ok");
            drop(db);
            drop(daemon);
            let daemon = Daemon::start(Options {
                keep_data: true,
                ..Default::default()
            })
            .await;
            note("E7", format!(".part files after restart: {:?}", parts()));
            assert!(parts().is_empty(), "[E7] B9: .part survives a restart");
            drop(daemon);
        }
    });
}
