//! `.api()` must never report success for work it did not do, or did to something else.

#[path = "common/fake_daemon.rs"]
mod fake_daemon;

use fake_daemon::FakeDaemon;
use oxos::docker::api::map_cli_args;
use oxos::docker::core::types::{Cpu, ResolveImage};
use oxos::docker::{DockerCli, DockerError, DockerStreamEvent};

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}

fn ok(body: &str) -> (u16, Vec<u8>) {
    (200, body.as_bytes().to_vec())
}

fn frame(stream: u8, data: &str) -> Vec<u8> {
    let mut frame = vec![stream, 0, 0, 0];
    frame.extend((data.len() as u32).to_be_bytes());
    frame.extend(data.as_bytes());
    frame
}

#[tokio::test]
async fn image_rm_deletes_the_image() {
    let daemon = FakeDaemon::start(|_, _| ok(r#"[{"Deleted":"sha256:abc"}]"#));
    daemon
        .cli()
        .images()
        .rm("registry:5000/team/app:v1")
        .force()
        .api()
        .run()
        .await
        .unwrap();
    assert_eq!(daemon.lines(), ["DELETE /images/registry:5000/team/app:v1?force=true"]);
}

#[tokio::test]
async fn image_rm_of_a_missing_image_fails() {
    let daemon = FakeDaemon::start(|method, _| match method {
        "DELETE" => (404, br#"{"message":"No such image: app"}"#.to_vec()),
        _ => ok("tar bytes"),
    });
    let error = daemon.cli().images().rm("app").api().run().await.unwrap_err();
    assert!(matches!(error, DockerError::DockerApi { status: 404, .. }), "{error}");
}

fn exec_daemon(exit_code: i32) -> FakeDaemon {
    FakeDaemon::start(move |_, path| match path {
        "/containers/web/exec" => (201, br#"{"Id":"e1"}"#.to_vec()),
        "/exec/e1/start" => (200, [frame(1, "out\n"), frame(2, "err\n")].concat()),
        "/exec/e1/json" => ok(&format!(r#"{{"Running":false,"ExitCode":{exit_code}}}"#)),
        _ => (404, Vec::new()),
    })
}

#[tokio::test]
async fn a_failed_exec_is_an_error() {
    let daemon = exec_daemon(7);
    let error = daemon
        .cli()
        .containers()
        .exec("web")
        .api()
        .run(["false"])
        .await
        .unwrap_err();
    assert!(
        matches!(error, DockerError::CommandFailed { code: Some(7), .. }),
        "{error}"
    );

    let (sender, mut events) = tokio::sync::mpsc::channel(8);
    let streamed = daemon
        .cli()
        .containers()
        .exec("web")
        .api()
        .run_stream(["false"], sender)
        .await;
    assert!(streamed.is_err());
    assert!(events.recv().await.is_some());
}

#[tokio::test]
async fn exec_output_is_demultiplexed_and_dashed_arguments_reach_the_command() {
    let daemon = exec_daemon(0);
    let output = daemon
        .cli()
        .containers()
        .exec("web")
        .user("root")
        .api()
        .run(["ls", "-u", "/"])
        .await
        .unwrap();
    assert_eq!((output.stdout.as_str(), output.stderr.as_str()), ("out\n", "err\n"));
    let create: serde_json::Value = serde_json::from_str(&daemon.requests()[0].body).unwrap();
    assert_eq!(create["Cmd"], serde_json::json!(["ls", "-u", "/"]));
    assert_eq!(create["User"], "root");
}

#[tokio::test]
async fn exec_with_stdin_is_refused_rather_than_run_through_the_cli() {
    let daemon = exec_daemon(0);
    let error = daemon
        .cli()
        .containers()
        .exec("web")
        .interactive()
        .api()
        .run_with_stdin(["cat"], "x")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("stdin"), "{error}");
}

#[tokio::test]
async fn a_volume_exists_only_when_the_daemon_lists_it() {
    let empty = FakeDaemon::start(|_, _| ok(r#"{"Volumes":null,"Warnings":null}"#));
    assert!(!empty.cli().volumes().list().api().exists().await.unwrap());

    let one = FakeDaemon::start(|_, _| ok(r#"{"Volumes":[{"Name":"pg","Driver":"local"}]}"#));
    let volumes = one.cli().volumes().list().api().list().await.unwrap();
    assert_eq!(volumes.len(), 1);
    assert_eq!(volumes[0].name, "pg");
}

#[tokio::test]
async fn list_rows_carry_the_cli_field_names() {
    let daemon = FakeDaemon::start(|_, path| match path {
        "/containers/json?all=true" => ok(
            r#"[{"Id":"0123456789abcdef","Names":["/web"],"State":"running","Ports":[{"IP":"0.0.0.0","PrivatePort":80,"PublicPort":8080,"Type":"tcp"}]}]"#,
        ),
        "/services?status=true" => ok(
            r#"[{"ID":"s1","Spec":{"Name":"api","Mode":{"Replicated":{}}},"ServiceStatus":{"RunningTasks":1,"DesiredTasks":2}}]"#,
        ),
        _ => ok("[]"),
    });
    let containers = daemon.cli().containers().ps().all().api().list().await.unwrap();
    assert_eq!(containers[0].id, "0123456789ab");
    assert_eq!(containers[0].names, "web");
    assert_eq!(containers[0].ports, "0.0.0.0:8080->80/tcp");

    let services = daemon.cli().services().list().api().run_json().await.unwrap();
    assert_eq!(
        (services[0].name.as_str(), services[0].replicas.as_str()),
        ("api", "1/2")
    );
}

#[tokio::test]
async fn service_ps_reads_tasks_and_fails_for_a_missing_service() {
    let daemon = FakeDaemon::start(|_, path| match path {
        "/services/api" => ok("{}"),
        "/services" => ok(r#"[{"ID":"s1","Spec":{"Name":"api"}}]"#),
        "/nodes" => ok("[]"),
        path if path.starts_with("/tasks?") => {
            ok(r#"[{"ID":"t1","ServiceID":"s1","Slot":1,"Status":{"State":"running"}}]"#)
        }
        _ => (404, br#"{"message":"service nope not found"}"#.to_vec()),
    });
    let tasks = daemon.cli().services().ps("api").api().run_json().await.unwrap();
    assert_eq!(tasks[0].name, "api.1");
    assert!(daemon.cli().services().ps("nope").api().run_json().await.is_err());
}

fn service_daemon() -> FakeDaemon {
    FakeDaemon::start(|method, _| match method {
        "GET" => ok(r#"{"Version":{"Index":4},"Spec":{"Name":"api","TaskTemplate":{"ContainerSpec":{}}}}"#),
        _ => ok(r#"{"Warnings":[]}"#),
    })
}

#[tokio::test]
async fn an_unmapped_service_update_flag_never_picks_another_service() {
    let daemon = service_daemon();
    let error = daemon
        .cli()
        .services()
        .update("api")
        .network_add("web")
        .detach()
        .api()
        .run()
        .await
        .unwrap_err();
    assert!(error.to_string().contains("--network-add"), "{error}");
    assert_eq!(daemon.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn service_update_targets_the_named_service() {
    let daemon = service_daemon();
    daemon
        .cli()
        .services()
        .update("api")
        .health_retries(3)
        .detach()
        .api()
        .run()
        .await
        .unwrap_err();
    daemon
        .cli()
        .services()
        .update("api")
        .env_add("A", "1")
        .detach()
        .api()
        .run()
        .await
        .unwrap();
    assert_eq!(
        daemon.lines(),
        ["GET /services/api", "POST /services/api/update?version=4"]
    );
}

#[tokio::test]
async fn waiting_for_convergence_is_not_faked() {
    let daemon = service_daemon();
    let cli = daemon.cli();
    assert!(cli.services().update("api").image("a").api().run().await.is_err());
    assert!(cli.services().scale().service("api", 2).api().run().await.is_err());
    assert!(cli.services().rollback("api").api().run().await.is_err());
    assert!(cli.containers().create("nginx").api().run().await.is_err());
    assert_eq!(daemon.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn an_attached_run_is_refused() {
    let daemon = FakeDaemon::start(|_, _| (201, br#"{"Id":"c1"}"#.to_vec()));
    assert!(daemon.cli().containers().create("alpine").api().run().await.is_err());
    assert!(daemon.lines().is_empty());
}

#[tokio::test]
async fn create_maps_the_flags_it_used_to_drop() {
    let daemon = FakeDaemon::start(|_, _| (201, br#"{"Id":"c1"}"#.to_vec()));
    let id = daemon
        .cli()
        .containers()
        .create("alpine")
        .pid("host")
        .init()
        .cpus(Cpu::cores(1.5))
        .health_cmd("true")
        .command(["sh", "-c", "exit 0"])
        .api()
        .create()
        .await
        .unwrap();
    assert_eq!(id, "c1");
    let body: serde_json::Value = serde_json::from_str(&daemon.requests()[0].body).unwrap();
    assert_eq!(body["Image"], "alpine");
    assert_eq!(body["Cmd"], serde_json::json!(["sh", "-c", "exit 0"]));
    assert_eq!(body["HostConfig"]["PidMode"], "host");
    assert_eq!(body["HostConfig"]["Init"], true);
    assert_eq!(body["Healthcheck"]["Test"], serde_json::json!(["CMD-SHELL", "true"]));
}

#[test]
fn an_unknown_flag_is_never_read_as_the_image_or_dropped() {
    assert!(map_cli_args(&args("container create --gpus all nginx")).is_none());
    assert!(map_cli_args(&args("container rm --bogus web")).is_none());
    assert!(map_cli_args(&args("container update --memory lots web")).is_none());
    assert!(map_cli_args(&args("container stop web other")).is_none());
}

#[tokio::test]
async fn pull_asks_for_one_tag_and_reports_stream_errors() {
    let daemon = FakeDaemon::start(|_, _| ok("{\"status\":\"Pulling\"}\n{\"error\":\"manifest unknown\"}\n"));
    let error = daemon.cli().images().pull("nginx").api().pull().await.unwrap_err();
    assert!(error.to_string().contains("manifest unknown"), "{error}");
    assert_eq!(daemon.lines(), ["POST /images/create?fromImage=nginx&tag=latest"]);

    let (sender, _events) = tokio::sync::mpsc::channel(8);
    assert!(daemon.cli().images().pull("nginx").api().stream(sender).await.is_err());
}

#[tokio::test]
async fn push_sends_an_auth_header_and_reports_stream_errors() {
    let daemon = FakeDaemon::start(|_, _| ok("{\"errorDetail\":{},\"error\":\"denied\"}\n"));
    let error = daemon
        .cli()
        .images()
        .push("registry:5000/app:v1")
        .api()
        .run()
        .await
        .unwrap_err();
    assert!(error.to_string().contains("denied"), "{error}");
    assert_eq!(daemon.lines(), ["POST /images/registry:5000/app/push?tag=v1"]);
    assert!(daemon.requests()[0].headers.contains("x-registry-auth"));
}

#[test]
fn tag_splits_a_registry_port_from_the_tag() {
    let request = map_cli_args(&args("image tag app registry:5000/app")).unwrap();
    assert_eq!(request.path, "/images/app/tag?repo=registry%3A5000%2Fapp&tag=latest");
}

#[tokio::test]
async fn network_and_volume_create_use_the_api_and_return_the_identifier() {
    let daemon = FakeDaemon::start(|_, path| match path {
        "/networks/create" => (201, br#"{"Id":"n1","Warning":""}"#.to_vec()),
        _ => (201, br#"{"Name":"pg","Driver":"local"}"#.to_vec()),
    });
    let cli = daemon.cli();
    let network = cli
        .networks()
        .create("front")
        .subnet("10.1.0.0/24")
        .subnet("10.2.0.0/24")
        .gateway("10.2.0.1")
        .scope(oxos::docker::NetworkScope::Swarm)
        .api()
        .run()
        .await
        .unwrap();
    assert_eq!(network, "n1");
    assert_eq!(cli.volumes().create("pg").api().run().await.unwrap(), "pg");

    let body: serde_json::Value = serde_json::from_str(&daemon.requests()[0].body).unwrap();
    assert_eq!(body["Scope"], "swarm");
    assert_eq!(
        body["IPAM"]["Config"],
        serde_json::json!([{"Subnet": "10.1.0.0/24"}, {"Subnet": "10.2.0.0/24", "Gateway": "10.2.0.1"}])
    );
}

#[tokio::test]
async fn logs_are_demultiplexed_and_service_logs_ask_for_both_streams() {
    let daemon = FakeDaemon::start(|_, _| (200, [frame(1, "a\n"), frame(2, "b\n")].concat()));
    let logs = daemon
        .cli()
        .containers()
        .logs("web")
        .api()
        .output_streams()
        .await
        .unwrap();
    assert_eq!((logs.stdout.as_str(), logs.stderr.as_str()), ("a\n", "b\n"));
    daemon.cli().services().logs("api").api().run().await.unwrap();
    assert_eq!(daemon.lines()[1], "GET /services/api/logs?stdout=true&stderr=true");

    let (sender, mut events) = tokio::sync::mpsc::channel(8);
    daemon
        .cli()
        .containers()
        .logs("web")
        .api()
        .stream(sender)
        .await
        .unwrap();
    assert!(matches!(events.recv().await, Some(DockerStreamEvent::Stdout(data)) if data == b"a\n"));
}

#[tokio::test]
async fn host_and_context_are_refused_in_api_mode() {
    let daemon = FakeDaemon::start(|_, _| ok("[]"));
    let remote = daemon.cli().with_host("tcp://10.0.0.9:2375");
    assert!(remote.containers().ps().api().list().await.is_err());
    let context = daemon.cli().with_context("prod");
    assert!(context.containers().ps().api().list().await.is_err());
    assert!(daemon.lines().is_empty());
}

#[tokio::test]
async fn a_go_template_is_refused_rather_than_ignored() {
    let daemon = FakeDaemon::start(|_, _| ok("[]"));
    let cli = daemon.cli();
    let containers = cli.containers();
    let query = containers.ps().format("{{.ID}}").api();
    assert!(query.run().await.is_err());
}

#[tokio::test]
async fn system_info_goes_over_the_api() {
    let daemon = FakeDaemon::start(|_, _| ok(r#"{"ID":"daemon-1"}"#));
    let info = daemon.cli().system().info().api().run().await.unwrap();
    assert_eq!(info["ID"], "daemon-1");
    assert_eq!(daemon.lines(), ["GET /info"]);
}

#[tokio::test]
async fn an_empty_token_or_unlock_key_is_an_error() {
    let daemon = FakeDaemon::start(|_, _| ok("{}"));
    let cli = daemon.cli();
    assert!(cli.swarm().unlock_key().api().get().await.is_err());
    assert!(cli.swarm().unlock_key().api().rotate().await.is_err());
}

#[tokio::test]
async fn a_build_that_would_ignore_dockerignore_is_refused() {
    let context = tempfile::tempdir().unwrap();
    std::fs::write(context.path().join(".dockerignore"), ".env\n").unwrap();
    let daemon = FakeDaemon::start(|_, _| ok(""));
    let error = daemon
        .cli()
        .images()
        .build(context.path())
        .api()
        .build()
        .await
        .unwrap_err();
    assert!(error.to_string().contains(".dockerignore"), "{error}");
    assert!(daemon.lines().is_empty());
}

#[tokio::test]
async fn a_build_sends_every_build_arg_and_reports_its_errors() {
    let context = tempfile::tempdir().unwrap();
    let daemon = FakeDaemon::start(|_, _| ok("{\"error\":\"RUN failed\"}\n"));
    let cli = daemon.cli();
    let images = cli.images();
    let build = images
        .build(context.path())
        .build_arg("A", "1")
        .build_arg("B", "2")
        .api();
    assert!(build.build().await.unwrap_err().to_string().contains("RUN failed"));
    let line = &daemon.lines()[0];
    assert!(
        line.contains("buildargs=%7B%22A%22%3A%221%22%2C%22B%22%3A%222%22%7D"),
        "{line}"
    );
}

#[tokio::test]
async fn a_decode_error_names_the_field() {
    let error = oxos::docker::decode::<std::collections::HashMap<String, Vec<i64>>>(r#"{"Memory":["x"]}"#).unwrap_err();
    assert!(error.to_string().contains("at `Memory[0]`"), "{error}");
    assert!(oxos::docker::decode::<serde_json::Value>("{} trailing").is_err());
    let _ = (DockerCli::new_local(), ResolveImage::Always);
}

#[tokio::test]
async fn port_is_read_from_inspect_and_wait_prints_the_exit_code() {
    let daemon = FakeDaemon::start(|_, path| match path {
        "/containers/web/json" => {
            ok(r#"{"NetworkSettings":{"Ports":{"80/tcp":[{"HostIp":"0.0.0.0","HostPort":"8080"}]}}}"#)
        }
        "/containers/web/wait" => ok(r#"{"StatusCode":3}"#),
        _ => (404, Vec::new()),
    });
    let cli = daemon.cli();
    let ports = cli.containers().port("web").api().run().await.unwrap();
    assert_eq!(ports.stdout, "80/tcp -> 0.0.0.0:8080\n");
    let waited = cli.containers().wait("web").api().run().await.unwrap();
    assert_eq!(waited.stdout, "3");
}

#[tokio::test]
async fn stats_cover_every_container_in_the_cli_shape() {
    let daemon = FakeDaemon::start(|_, path| {
        let name = if path.contains("/a/") { "/a" } else { "/b" };
        ok(&format!(
            r#"{{"name":"{name}","memory_stats":{{"usage":1048576,"limit":2097152}}}}"#
        ))
    });
    let stats = daemon
        .cli()
        .containers()
        .stats("a")
        .containers(["b"])
        .no_stream()
        .api()
        .run()
        .await
        .unwrap();
    let rows: Vec<serde_json::Value> = oxos::docker::parse_json_lines(&stats.stdout).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((&rows[1]["Name"], &rows[1]["MemPerc"]), (&"b".into(), &"50.00%".into()));
}

#[test]
fn filters_are_sent_as_the_engine_reads_them() {
    let events = map_cli_args(&args("system events --filter type=container")).unwrap();
    assert_eq!(events.path, "/events?filters=%7B%22type%22%3A%5B%22container%22%5D%7D");
    let prune = map_cli_args(&args("volume prune --force --all --filter label=keep")).unwrap();
    // Key order follows serde_json's `preserve_order` feature, which a workspace build turns on.
    let filters = prune.path.strip_prefix("/volumes/prune?filters=").unwrap();
    assert!(filters.contains("%22all%22%3A%5B%22true%22%5D"), "{filters}");
    assert!(filters.contains("%22label%22%3A%5B%22keep%22%5D"), "{filters}");
}

#[tokio::test]
async fn login_auth_is_sent_base64url_encoded() {
    let daemon = FakeDaemon::start(|_, _| ok(r#"{"Status":"Login Succeeded"}"#));
    let cli = daemon.cli();
    cli.system()
        .login()
        .username("u")
        .password("~~~~~~~~")
        .api()
        .run()
        .await
        .unwrap();
    cli.images().pull("app").api().pull().await.unwrap();
    let headers = daemon.requests()[1].headers.clone();
    let auth = headers
        .lines()
        .find_map(|line| line.strip_prefix("x-registry-auth: "))
        .unwrap();
    assert!(!auth.contains(['+', '/']), "{auth}");
}

fn swarm_daemon() -> FakeDaemon {
    FakeDaemon::start(|_, _| ok(r#"{"Version":{"Index":9},"Spec":{},"TLSInfo":{"TrustRoot":"PEM"}}"#))
}

#[tokio::test]
async fn swarm_ca_applies_the_expiry_and_reads_without_writing() {
    let daemon = swarm_daemon();
    let cli = daemon.cli();
    assert_eq!(cli.swarm().ca().api().run().await.unwrap().stdout, "PEM");
    assert!(cli.swarm().ca().rotate().api().run().await.is_err());
    cli.swarm().ca().cert_expiry("2h").api().run().await.unwrap();
    let requests = daemon.requests();
    let update = requests.last().unwrap();
    assert_eq!(update.line, "POST /swarm/update?version=9");
    assert!(
        update.body.contains(r#""NodeCertExpiry":7200000000000"#),
        "{}",
        update.body
    );
    assert_eq!(requests.iter().filter(|seen| seen.line.starts_with("POST")).count(), 1);
}

#[tokio::test]
async fn image_save_writes_the_archive_and_import_keeps_its_message() {
    let daemon = FakeDaemon::start(|_, _| ok("archive"));
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("app.tar");
    let cli = daemon.cli();
    cli.images()
        .save("app")
        .output(file.to_str().unwrap())
        .api()
        .run()
        .await
        .unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"archive");
    cli.images()
        .import("https://host/fs.tar")
        .message("base")
        .api()
        .run()
        .await
        .unwrap();
    assert_eq!(
        daemon.lines(),
        [
            "GET /images/app/get",
            "POST /images/create?fromSrc=https%3A%2F%2Fhost%2Ffs.tar&message=base"
        ]
    );
}

#[tokio::test]
async fn env_add_replaces_the_variable_of_the_same_name() {
    let daemon = FakeDaemon::start(|method, _| match method {
        "GET" => ok(r#"{"Version":{"Index":1},"Spec":{"TaskTemplate":{"ContainerSpec":{"Env":["A=old","B=2"]}}}}"#),
        _ => ok("{}"),
    });
    daemon
        .cli()
        .services()
        .update("api")
        .env_add("A", "new")
        .detach()
        .api()
        .run()
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&daemon.requests()[1].body).unwrap();
    assert_eq!(
        body["TaskTemplate"]["ContainerSpec"]["Env"],
        serde_json::json!(["B=2", "A=new"])
    );
}
