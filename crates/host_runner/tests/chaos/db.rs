use crate::fake_db::{self, FakeDb, Mode};
use crate::fake_docker::FakeDocker;
use crate::harness::*;
use agent_grpc::v1::DbMetricsStatus;
use host_runner::db_metrics::{Database, Poller};
use host_runner::db_studio::{self, DbEngine, DbTarget, StudioQueryRequest};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn target(engine: DbEngine, port: u16, password: &str) -> DbTarget {
    DbTarget {
        engine,
        host: "127.0.0.1".into(),
        port,
        database: None,
        user: Some("default".into()),
        password: Some(password.into()),
    }
}

fn database(name: String, engine: DbEngine, port: u16, password: &str) -> Database {
    Database {
        name,
        target: target(engine, port, password),
        reachable: true,
    }
}

fn query(text: &str, timeout_secs: u32) -> StudioQueryRequest {
    StudioQueryRequest {
        query: text.into(),
        read_only: false,
        limit: None,
        timeout_secs: Some(timeout_secs),
    }
}

fn own_fds() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s1_dead_databases_before_healthy_ones() {
    scenario(async {
        for dead in [20, 30] {
            let hung = fake_db::redis(Mode::Hang).await;
            let good = fake_db::redis(Mode::Ok).await;
            let list: Vec<_> = (0..dead)
                .map(|i| database(format!("dead-{i}"), DbEngine::Redis, hung.port, "p"))
                .chain((0..4).map(|i| database(format!("good-{i}"), DbEngine::Redis, good.port, "p")))
                .collect();
            let started = Instant::now();
            let polled = Poller::default().poll(list, 0).await;
            let healthy = polled.iter().filter(|p| p.status == DbMetricsStatus::Ok).count();
            note(
                "S1",
                format!(
                    "{dead} hung + 4 healthy: {healthy} read, {} statuses, {:?}",
                    polled.len(),
                    started.elapsed()
                ),
            );
            assert!(started.elapsed() < Duration::from_secs(6) && polled.len() == dead + 4);
            if dead == 20 {
                assert_eq!(healthy, 4);
            }
        }
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s2_password_rotation() {
    scenario(async {
        for engine in [DbEngine::Redis, DbEngine::Postgres] {
            let server: FakeDb = match engine {
                DbEngine::Redis => fake_db::redis(Mode::AuthRefused).await,
                _ => fake_db::postgres(Mode::AuthRefused).await,
            };
            let mut poller = Poller::default();
            for tick in 0..5 {
                let polled = poller
                    .poll(vec![database("db".into(), engine, server.port, "CANARY-OLD-1")], tick)
                    .await;
                assert_eq!(polled[0].status, DbMetricsStatus::AuthFailed);
            }
            let attempts = server.logins.load(Ordering::SeqCst);
            // The redeploy: same name, new password that the server accepts.
            *server.mode.lock().unwrap() = Mode::Ok;
            let polled = poller
                .poll(vec![database("db".into(), engine, server.port, "CANARY-NEW-2")], 6)
                .await;
            let tried = server.logins.load(Ordering::SeqCst) - attempts;
            note(
                "S2",
                format!(
                    "{engine:?}: {attempts} attempts in 5 ticks; after new credentials tried={tried} status={:?}",
                    polled[0].status
                ),
            );
            assert_eq!(attempts, 1);
            assert!(
                tried >= 1,
                "[S2] B15: new credentials are not tried until the backoff ends"
            );
        }
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s3_hung_studio() {
    scenario(async {
        for (engine, mode) in [
            (DbEngine::Redis, Mode::Hang),
            (DbEngine::Postgres, Mode::Hang),
            (DbEngine::Postgres, Mode::Ok),
        ] {
            let server = match engine {
                DbEngine::Redis => fake_db::redis(mode).await,
                _ => fake_db::postgres(mode).await,
            };
            let before = own_fds();
            let mut slowest = Duration::ZERO;
            for _ in 0..20 {
                let started = Instant::now();
                let sql = if engine == DbEngine::Redis { "GET a" } else { "SELECT 1" };
                assert!(
                    db_studio::query(&target(engine, server.port, "p"), &query(sql, 1))
                        .await
                        .is_err()
                );
                slowest = slowest.max(started.elapsed());
            }
            tokio::time::sleep(Duration::from_secs(8)).await;
            let open = server.open.load(Ordering::SeqCst);
            note(
                "S3",
                format!(
                    "{engine:?} {mode:?}: slowest {slowest:?}, connections still open {open}, fds {before} -> {}",
                    own_fds()
                ),
            );
            assert!(slowest < Duration::from_millis(1600), "[S3] deadline missed");
            assert_eq!(open, 0, "[S3] B8: timed-out connections are never closed");
        }
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s6_result_bomb() {
    scenario(async {
        let daemon = Daemon::start(Options::default()).await;
        let server = fake_db::redis(Mode::Bomb(300 << 20)).await;
        let mut client = daemon.client().await;
        let request = agent_grpc::v1::DbStudioRequest {
            target: Some(agent_grpc::v1::DbStudioTarget {
                engine: agent_grpc::v1::DbStudioEngine::Redis.into(),
                host: "127.0.0.1".into(),
                port: server.port.into(),
                ..Default::default()
            }),
            operation: Some(agent_grpc::v1::db_studio_request::Operation::Query(
                agent_grpc::v1::DbQuery {
                    query: "GET big".into(),
                    read_only: true,
                    timeout_secs: 20,
                    ..Default::default()
                },
            )),
        };
        let result = client.db_studio(request).await;
        let v = daemon.vitals();
        note(
            "S6",
            format!(
                "300 MB redis value: {:?}, daemon hwm {} kB",
                result.map(|_| ()).map_err(|e| e.code()),
                v.hwm_kb
            ),
        );
        assert!(
            v.hwm_kb < daemon.base.rss_kb + 32 * 1024,
            "[S6] B7: the whole reply is buffered ({} kB)",
            v.hwm_kb
        );
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s8_redis_input() {
    scenario(async {
        let server = fake_db::redis(Mode::Ok).await;
        let many = "PING\n".repeat(101);
        for script in [many.as_str(), "GET a\nFLUSHALL", "GET \"a"] {
            let request = StudioQueryRequest {
                read_only: true,
                ..query(script, 2)
            };
            assert!(
                db_studio::query(&target(DbEngine::Redis, server.port, "p"), &request)
                    .await
                    .is_err()
            );
        }
        assert_eq!(
            server.connections.load(Ordering::SeqCst),
            0,
            "[S8] a refused script connected"
        );
        note(
            "S8",
            "101 commands, mixed read-only and unclosed quote refused without connecting",
        );
    });
}

#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s10_secret_leaks() {
    scenario(async {
        const CANARY: &str = "CANARY-PG-01-9c1e";
        let log = Captured::default();
        let out = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || out.clone())
            .finish();
        let _guard = tracing::subscriber::set_global_default(subscriber);
        let mut texts = String::new();
        for mode in [Mode::AuthRefused, Mode::Garbage, Mode::Hang] {
            for engine in [DbEngine::Redis, DbEngine::Postgres] {
                let server = match engine {
                    DbEngine::Redis => fake_db::redis(mode).await,
                    _ => fake_db::postgres(mode).await,
                };
                let sql = if engine == DbEngine::Redis { "GET a" } else { "SELECT 1" };
                if let Err(error) = db_studio::query(&target(engine, server.port, CANARY), &query(sql, 1)).await {
                    texts.push_str(error.message());
                }
            }
        }
        texts.push_str(&String::from_utf8_lossy(&log.0.lock().unwrap()));
        use base64::Engine as _;
        let forms = [
            CANARY.to_string(),
            base64::engine::general_purpose::STANDARD.encode(CANARY),
            hex::encode(CANARY),
        ];
        note("S10", format!("{} bytes of errors and trace logs scanned", texts.len()));
        for form in forms {
            assert!(!texts.contains(&form), "[S10] password leaked");
        }
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s1b_hung_inspects_hide_no_database() {
    scenario(async {
        let fake = FakeDocker::start(0);
        *fake.state.containers.lock().unwrap() = (0..8)
            .map(|i| (format!("c{i:05}"), format!("openoxide-svc-{i}")))
            .collect();
        fake.state
            .hung
            .lock()
            .unwrap()
            .extend((0..3).map(|i| format!("c{i:05}")));
        let policy = host_runner::capabilities::exec::Policy {
            unix_sockets: vec![SOCKET.into()],
            ..Default::default()
        };
        let listed: Vec<wasm_monitor::docker_stats::Container> = serde_json::from_value(serde_json::Value::Array(
            (0..8)
                .map(|i| serde_json::json!({"Id": format!("c{i:05}"), "Names": [format!("/openoxide-svc-{i}")]}))
                .collect(),
        ))
        .unwrap();
        let found = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            host_runner::db_metrics::discovery::discover(&policy, SOCKET, &listed, deadline)
        })
        .await
        .unwrap();
        note(
            "S1b",
            format!("3 hung inspects before 5 healthy: {} databases found", found.len()),
        );
        assert_eq!(found.len(), 5, "[S1b] B16: hung inspects hide later databases");
    });
}

/// A MongoDB that answers the handshake, then asks for two billion rounds of PBKDF2.
async fn scram_bomb() -> (u16, tokio::task::JoinHandle<()>) {
    use mongodb::bson::{Binary, Document, doc, spec::BinarySubtype};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                loop {
                    let mut head = [0u8; 16];
                    if stream.read_exact(&mut head).await.is_err() {
                        return;
                    }
                    let word = |i: usize| i32::from_le_bytes(head[i..i + 4].try_into().unwrap());
                    let (length, request, opcode) = (word(0) as usize, word(4), word(12));
                    let mut body = vec![0u8; length - 16];
                    if stream.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    let at = if opcode == 2004 {
                        4 + body[4..].iter().position(|b| *b == 0).unwrap() + 1 + 8
                    } else {
                        5
                    };
                    let command = Document::from_reader(&body[at..]).unwrap();
                    let reply = if command.contains_key("saslStart") {
                        let sent = command.get_binary_generic("payload").unwrap();
                        let nonce = String::from_utf8_lossy(sent).split("r=").nth(1).unwrap().to_string();
                        let first = format!("r={nonce}server,s=c2FsdHNhbHRzYWx0c2FsdA==,i=2147483647");
                        doc! {"conversationId": 1, "done": false, "payload": Binary { subtype: BinarySubtype::Generic, bytes: first.into_bytes() }, "ok": 1.0}
                    } else {
                        doc! {"ismaster": true, "isWritablePrimary": true, "helloOk": true, "maxWireVersion": 21, "minWireVersion": 0,
                        "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000, "maxWriteBatchSize": 100000, "ok": 1.0}
                    };
                    let mut payload = Vec::new();
                    reply.to_writer(&mut payload).unwrap();
                    let (kind, prefix) = if opcode == 2004 {
                        let mut prefix = vec![0u8; 20];
                        prefix[16..20].copy_from_slice(&1i32.to_le_bytes());
                        (1i32, prefix)
                    } else {
                        (2013, vec![0u8; 5])
                    };
                    let mut message = Vec::new();
                    for part in [(16 + prefix.len() + payload.len()) as i32, 0, request, kind] {
                        message.extend(part.to_le_bytes());
                    }
                    message.extend(prefix);
                    message.extend(payload);
                    if stream.write_all(&message).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, task)
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s4_scram_bomb() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let (port, server) = scram_bomb().await;
        let probe = Probe::start(&daemon).await;
        let mut client = daemon.client().await;
        let request = agent_grpc::v1::DbStudioRequest {
            target: Some(agent_grpc::v1::DbStudioTarget {
                engine: agent_grpc::v1::DbStudioEngine::Mongodb.into(),
                host: "127.0.0.1".into(),
                port: port.into(),
                user: Some("root".into()),
                password: Some("p".into()),
                ..Default::default()
            }),
            operation: Some(agent_grpc::v1::db_studio_request::Operation::Query(
                agent_grpc::v1::DbQuery {
                    query: r#"{"ping":1}"#.into(),
                    read_only: true,
                    timeout_secs: 2,
                    ..Default::default()
                },
            )),
        };
        let started = Instant::now();
        let result = tokio::time::timeout(Duration::from_secs(10), client.db_studio(request)).await;
        note(
            "S4",
            format!(
                "studio against a SCRAM bomb after {:?}: {:?}",
                started.elapsed(),
                result.map(|r| r.map(drop).map_err(|e| e.code()))
            ),
        );
        let latency = probe.report("S4");
        server.abort();
        daemon.healthy("S4");
        assert!(latency, "[S4] B5: PBKDF2 blocks the async thread");
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s5_wide_documents() {
    require();
    let mut document = mongodb::bson::Document::new();
    for i in 0..100_000 {
        document.insert(format!("k{i}"), 1);
    }
    let started = Instant::now();
    let output = db_studio::mongo::table(vec![document], db_studio::Limits::new(None, None));
    let took = started.elapsed();
    drop(output);
    note("S5", format!("table of one document with 100000 keys: {took:?}"));
    assert!(
        took < Duration::from_millis(500),
        "[S5] B6: column discovery is quadratic"
    );
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn s7_huge_counters() {
    require();
    use host_runner::db_metrics::stats;
    let max = u64::MAX;
    let status = serde_json::json!({
        "opcounters": {"insert": max, "query": max, "update": max, "delete": max, "getmore": max, "command": max},
        "connections": {"current": max, "available": max},
    });
    let reading = std::panic::catch_unwind(|| stats::mongo(&status));
    note("S7", format!("u64::MAX counters: panicked={}", reading.is_err()));
    assert!(reading.is_ok(), "[S7] B24: counter sums overflow");
}
