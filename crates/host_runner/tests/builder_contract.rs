//! Argv built by the real `os` builders, recorded from an Agent executor and put through the host's
//! allow-list. A builder that changes a flag the host does not know fails here, not on a server.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use host_runner::capabilities::exec::{ExecError, ExecRequest, Policy, validate};
use os::OsCli;
use os::archive::tar::{TarCompression, TarOverwritePolicy};
use os::docker::core::Protocol;
use os::docker::core::types::{NodeAvailability, NodeRole, ResolveImage, SwarmRole};
use os::docker::handles::services::{
    FailureAction, MountTarget, PayloadMount, PayloadName, PublishedPort, ServiceMount, SpreadPreference, UpdateOrder,
};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use os::git::types::GitAuth;
use os::rclone::{RcloneBuilder, RcloneCommand, RcloneTarget};
use tokio::sync::mpsc;

const TOKEN: &str = "SWMTKN-1-49nj1cmql0jkz5s954yi3oex3nedyz0fb0xx14ie39trti4wxv-8vxv8rssmk743ojnwacrr2e7c";

#[derive(Debug, Default)]
struct Recorder(Mutex<Vec<AgentCommandRequest>>);

#[async_trait]
impl AgentTransport for Recorder {
    async fn execute(&self, request: AgentCommandRequest, _: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        self.0.lock().unwrap().push(request);
        Ok(0)
    }
}

struct Host {
    recorder: Arc<Recorder>,
    executor: CommandExecutor,
    dir: tempfile::TempDir,
}

impl Host {
    fn new() -> Self {
        let recorder = Arc::new(Recorder::default());
        Self {
            executor: CommandExecutor::Agent(AgentExecutor::new(recorder.clone())),
            recorder,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn os(&self) -> OsCli<'_> {
        OsCli::new(&self.executor)
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).display().to_string()
    }

    fn take(&self) -> Vec<AgentCommandRequest> {
        std::mem::take(&mut self.recorder.0.lock().unwrap())
    }

    fn check(&self, request: &AgentCommandRequest) -> Result<(), ExecError> {
        check(self.dir.path(), &request.program, &request.args)
    }

    fn assert_all_accepted(&self, expected: usize) {
        let requests = self.take();
        assert_eq!(requests.len(), expected, "a builder sent nothing: {requests:?}");
        for request in requests {
            self.check(&request)
                .unwrap_or_else(|error| panic!("{} {:?}: {error}", request.program, request.args));
        }
    }

    /// Each command must be refused for the reason given, so a changed allow-list shows up here.
    fn assert_all_refused(&self, reasons: &[&str]) {
        let requests = self.take();
        assert_eq!(requests.len(), reasons.len(), "{requests:?}");
        for (request, reason) in requests.iter().zip(reasons) {
            match self.check(request) {
                Err(ExecError::Denied(message)) => assert!(message.contains(reason), "{message} lacks {reason}"),
                other => panic!(
                    "{} {:?}: expected a refusal, got {other:?}",
                    request.program, request.args
                ),
            }
        }
    }
}

fn check(root: &Path, program: &str, args: &[String]) -> Result<(), ExecError> {
    let policy = Policy {
        fs_roots: vec![root.to_path_buf()],
        tee_prefixes: vec![root.to_path_buf()],
        ..Default::default()
    };
    let request = ExecRequest {
        program: program.into(),
        args: args.to_vec(),
        stdin: None,
        timeout_ms: None,
        cwd: None,
        stream: false,
    };
    match validate(&policy, &request) {
        // A machine without the program still proves the arguments passed the policy.
        Ok(_) | Err(ExecError::Spawn(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

#[tokio::test]
async fn stack_commands_are_accepted() {
    let host = Host::new();
    let stacks = host.os().docker();
    let stacks = stacks.stacks();
    let file = host.path("stack.yml");

    let _ = stacks
        .deploy("web")
        .compose_file(&file)
        .prune()
        .with_registry_auth()
        .resolve_image(ResolveImage::Always)
        .env("TAG", "1")
        .run()
        .await;
    let _ = stacks.remove("web").run().await;
    let _ = stacks.list().run_json().await;
    let _ = stacks.ps("web").run_json().await;
    let _ = stacks.services("web").format("{{.Name}}").run().await;
    let _ = stacks.config().compose_file(&file).run().await;

    host.assert_all_accepted(6);
}

#[tokio::test]
async fn service_commands_are_accepted() {
    let host = Host::new();
    let docker = host.os().docker();
    let services = docker.services();

    let _ = services.list().run_json().await;
    let _ = services.ps("web").no_trunc().run_json().await;
    let _ = services
        .logs("web")
        .follow()
        .timestamps()
        .since("1h")
        .no_task_ids()
        .tail("200")
        .run()
        .await;
    let _ = services.inspect_cmd("web").run().await;
    let _ = services.inspect("web").await;
    let _ = services.scale().detach().service("web", 2).run().await;
    let _ = services.rollback("web").detach().run().await;
    let _ = services.remove("web").run().await;
    let _ = services
        .update("web")
        .image("nginx:1.27")
        .replicas(2)
        .force()
        .label_add("tier", "front")
        .label_rm("old")
        .env_add("A", "b")
        .env_rm("C")
        .limit_memory("512M")
        .limit_cpu("0.5")
        .reserve_cpu("0.25")
        .reserve_memory("128M")
        .update_parallelism(1)
        .update_delay("10s")
        .update_order(UpdateOrder::StartFirst)
        .update_failure_action(FailureAction::Rollback)
        .rollback_order(UpdateOrder::StopFirst)
        .rollback_parallelism(1)
        .rollback_delay("5s")
        .network_add("openoxide-network")
        .network_rm("old-network")
        .constraint_add("node.role==worker")
        .constraint_rm("node.labels.zone!=a")
        .health_cmd("curl -f http://localhost")
        .health_interval("30s")
        .health_timeout("5s")
        .health_retries(3)
        .health_start_period("10s")
        .with_registry_auth()
        .detach()
        .run()
        .await;

    host.assert_all_accepted(9);
}

/// Known gap: the ten publish, mount, config, secret and placement flags of `ServiceUpdateBuilder`
/// are not on the host's list. `--mount-add` can bind any host path, so it needs a rule of its own
/// before it is let through.
#[tokio::test]
async fn service_update_spec_flags_are_still_refused() {
    let host = Host::new();
    let docker = host.os().docker();
    let update = || docker.services().update("web");
    let target = MountTarget::new("/data").unwrap();
    let payload = PayloadName::new("app").unwrap();
    let spread = SpreadPreference::node_label("zone").unwrap();

    let _ = update().publish_add(PublishedPort::new(8080, 80).unwrap()).run().await;
    let _ = update().publish_rm(80, Protocol::Tcp).run().await;
    let _ = update()
        .mount_add(ServiceMount::volume("data", target.clone()).unwrap())
        .run()
        .await;
    let _ = update().mount_rm(&target).run().await;
    let _ = update().config_add(PayloadMount::new(payload.clone())).run().await;
    let _ = update().config_rm(&payload).run().await;
    let _ = update().secret_add(PayloadMount::new(payload.clone())).run().await;
    let _ = update().secret_rm(&payload).run().await;
    let _ = update().placement_pref_add(&spread).run().await;
    let _ = update().placement_pref_rm(&spread).run().await;

    host.assert_all_refused(&[
        "--publish-add",
        "--publish-rm",
        "--mount-add",
        "--mount-rm",
        "--config-add",
        "--config-rm",
        "--secret-add",
        "--secret-rm",
        "--placement-pref-add",
        "--placement-pref-rm",
    ]);
}

#[tokio::test]
async fn node_secret_and_config_commands_are_accepted() {
    let host = Host::new();
    let docker = host.os().docker();
    let nodes = docker.nodes();
    let file = host.path("payload");

    let _ = nodes.list().run_json().await;
    let _ = nodes.inspect_all(&["node1".to_string()]).await;
    let _ = nodes.ps("node1").run_json().await;
    let _ = nodes
        .update("node1")
        .availability(NodeAvailability::Drain)
        .role(NodeRole::Manager)
        .label("zone", "a")
        .remove_label("old")
        .run()
        .await;
    let _ = nodes.remove("node1").force().run().await;

    let secrets = docker.secrets();
    let _ = secrets.create("s1").from_string("x").label("app", "web").run().await;
    let _ = secrets.create("s2").from_file(&file).run().await;
    let _ = secrets.list().run_json().await;
    let _ = secrets.remove("s1").run().await;

    let configs = docker.configs();
    let _ = configs.create("c1").from_string("x").label("app", "web").run().await;
    let _ = configs.create("c2").from_file(&file).run().await;
    let _ = configs.list().run_json().await;
    let _ = configs.remove("c1").run().await;

    host.assert_all_accepted(13);
}

/// Known gap: `node promote|demote` and `secret|config inspect` have builders but no host rule.
#[tokio::test]
async fn promote_demote_and_payload_inspect_are_still_refused() {
    let host = Host::new();
    let docker = host.os().docker();

    let _ = docker.nodes().promote("node1").run().await;
    let _ = docker.nodes().demote("node1").run().await;
    let _ = docker.secrets().inspect("s1").await;
    let _ = docker.configs().inspect("c1").await;

    host.assert_all_refused(&[
        "node `promote`",
        "node `demote`",
        "secret `inspect`",
        "config `inspect`",
    ]);
}

#[tokio::test]
async fn swarm_commands_are_accepted() {
    let host = Host::new();
    let docker = host.os().docker();
    let swarm = docker.swarm();

    let _ = swarm
        .init()
        .advertise_addr("10.0.0.1")
        .listen_addr("0.0.0.0:2377")
        .default_addr_pool("10.20.0.0/16")
        .default_addr_pool_mask_length(24)
        .force_new_cluster()
        .run()
        .await;
    let _ = swarm
        .join()
        .token(TOKEN)
        .advertise_addr("10.0.0.2")
        .listen_addr("0.0.0.0:2377")
        .remote("10.0.0.1:2377")
        .run()
        .await;
    let _ = swarm.leave().force().run().await;
    let _ = swarm.join_token().get(SwarmRole::Worker).await;
    let _ = swarm.join_token().rotate(SwarmRole::Manager).await;
    let _ = swarm
        .update()
        .autolock(true)
        .task_history_limit(5)
        .cert_expiry("2160h")
        .run()
        .await;
    let _ = swarm.ca().rotate().detach().cert_expiry("2160h").run().await;
    let _ = swarm.unlock("SWMKEY-1-abc").run().await;
    let _ = swarm.unlock_key().get().await;
    let _ = swarm.unlock_key().rotate().await;

    host.assert_all_accepted(10);
}

/// Known gap: builder options the host leaves out on purpose or has not needed yet.
#[tokio::test]
async fn unused_swarm_options_are_still_refused() {
    let host = Host::new();
    let docker = host.os().docker();
    let swarm = docker.swarm();

    let _ = swarm.init().data_path_port(4790).run().await;
    let _ = swarm
        .join()
        .token(TOKEN)
        .data_path_port(4790)
        .remote("10.0.0.1:2377")
        .run()
        .await;
    let _ = swarm.update().snapshot_interval(100).run().await;
    let _ = swarm.update().dispatcher_heartbeat("5s").run().await;
    let _ = swarm
        .ca()
        .rotate()
        .external_ca("protocol=cfssl,url=https://ca")
        .run()
        .await;
    let _ = swarm.ca().rotate().ca_cert("/tmp/ca.pem").run().await;
    let _ = swarm.ca().rotate().ca_key("/tmp/ca.key").run().await;

    host.assert_all_refused(&[
        "--data-path-port",
        "--data-path-port",
        "--snapshot-interval",
        "--dispatcher-heartbeat",
        "--external-ca",
        "--ca-cert",
        "--ca-key",
    ]);
}

#[tokio::test]
async fn git_over_an_ssh_key_is_accepted() {
    let host = Host::new();
    let auth = GitAuth::SshKey(host.path("keys/deploy"));

    let _ = host
        .os()
        .git()
        .clone("git@example.com:app.git")
        .branch("main")
        .destination(&host.path("repo"))
        .auth(auth)
        .run()
        .await;

    let requests = host.take();
    assert!(
        requests[0].args[1].starts_with("core.sshCommand=ssh -i '"),
        "{requests:?}"
    );
    host.check(&requests[0]).unwrap();
}

#[tokio::test]
async fn file_archive_and_rclone_commands_are_accepted() {
    let host = Host::new();
    let os = host.os();
    let (dir, file, archive) = (host.path("app"), host.path("app/.env"), host.path("app.tar.gz"));

    let _ = os.dir(dir.as_str()).create().with_parents().run().await;
    let _ = os.dir(dir.as_str()).exists().run().await;
    let _ = os.dir(dir.as_str()).delete().run().await;
    let _ = os.file(file.as_str()).exists().run().await;
    let _ = os.file(file.as_str()).write("A=1").execute().await;
    let _ = os.file(file.as_str()).delete().run().await;
    let _ = os
        .file(file.as_str())
        .write_stdin()
        .private()
        .atomic()
        .execute(b"A=1")
        .await;
    let _ = os.archive(archive.as_str()).tar().extract_to(dir.as_str()).run().await;
    let _ = os
        .archive(archive.as_str())
        .tar()
        .compression(TarCompression::None)
        .extract_to(dir.as_str())
        .run()
        .await;
    let _ = os
        .archive(archive.as_str())
        .zip()
        .extract_to(dir.as_str())
        .overwrite()
        .quiet()
        .run()
        .await;
    let _ = RcloneBuilder::new(RcloneCommand::Copyto)
        .transfers(4)
        .retries(3)
        .source(RcloneTarget::Local { path: archive.clone() })
        .destination(RcloneTarget::Sftp {
            host: "10.0.0.3".into(),
            port: Some(22),
            user: "backup".into(),
            pass: Some("hunter2".into()),
            key_file: None,
            key_use_agent: false,
            path: "/backups/app.tar.gz".into(),
        })
        .execute(&host.executor)
        .await;

    let requests = host.take();
    let rclone = requests.last().unwrap();
    assert_eq!(rclone.program, "env");
    assert!(!rclone.args.iter().any(|arg| arg.contains("hunter2")), "{rclone:?}");
    assert_eq!(requests.len(), 13, "a builder sent nothing: {requests:?}");
    for request in &requests {
        host.check(request)
            .unwrap_or_else(|error| panic!("{} {:?}: {error}", request.program, request.args));
    }
}

/// Known gap: the host only takes `tar -xf|-xzf <archive> -C <dir>`. Creating, listing and extracting
/// with any further option is refused, although the panel's service move and release update use it.
#[tokio::test]
async fn tar_create_list_and_extract_options_are_still_refused() {
    let host = Host::new();
    let os = host.os();
    let (dir, archive) = (host.path("data"), host.path("data.tar"));
    let tar = || os.archive(archive.as_str()).tar().compression(TarCompression::None);

    let _ = tar().create().numeric_owner().entry_from(dir.as_str(), ".").run().await;
    let _ = tar().list().run().await;
    let _ = tar()
        .extract_to(dir.as_str())
        .numeric_owner()
        .preserve_permissions()
        .run()
        .await;
    let _ = os
        .archive(archive.as_str())
        .tar()
        .extract_to(dir.as_str())
        .no_same_owner()
        .run()
        .await;
    let _ = tar()
        .extract_to(dir.as_str())
        .overwrite_policy(TarOverwritePolicy::SkipExisting)
        .run()
        .await;

    host.assert_all_refused(&["tar only extracts"; 5]);
}
