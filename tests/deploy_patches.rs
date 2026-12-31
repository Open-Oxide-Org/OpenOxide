//! Where patchfiles land in a deployment, and what must be true before and after they do.

use app::jobs::DeployService;
use app::jobs::deploy_service::remember_blobs;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Deployment, DeploymentStatus, PatchOperation, Project, Server,
    ServerTransport, Service, ServiceKind, ServicePatch, ServiceStatus, User,
};
use app::services::log_files::{self, LogKind};
use laravel::db::{self, col};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

const RUNNING: &str = r#"{"Service":"web","Name":"web-1","State":"running","ExitCode":0}"#;
const BLOB: &str = "1111111111111111111111111111111111111111";

struct Fixture {
    server: Server,
    service: Service,
}

async fn fixture(tag: &str, kind: ServiceKind) -> laravel::Result<Fixture> {
    let user = create!(User {
        name: "Owner",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "patched",
        slug: format!("patched-{tag}"),
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "svc",
        kind: kind,
        port: 8080,
    })
    .await?;
    update!(service {
        source_type: Some("GIT"),
        repo_url: Some("https://git.example.com/acme/web.git"),
        status: ServiceStatus::Running,
        last_deployed_at: Some(laravel::now()),
    })
    .await?;

    Ok(Fixture { server, service })
}

impl Fixture {
    fn checkout(&self) -> String {
        match self.service.kind {
            ServiceKind::Compose => format!("/opt/openoxide/compose/{}/repo", self.service.id),
            _ => format!("/opt/openoxide/apps/{}", self.service.id),
        }
    }

    /// The path as the agent's command names it, quoted.
    fn file(&self, path: &str) -> String {
        format!("\"{}/{path}\"", self.checkout())
    }

    async fn patch(&self, operation: PatchOperation, path: &str, content: &str) -> laravel::Result<ServicePatch> {
        let content = (operation != PatchOperation::Delete).then_some(content);
        create!(ServicePatch {
            service_id: self.service.id,
            operation: operation,
            path: path,
            content: content,
            enabled: true,
        })
        .await
    }

    async fn written_before(&self, paths: &[&str]) -> laravel::Result<()> {
        let mut service = self.service.clone();
        let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
        update!(service {
            patched_paths: Some(paths)
        })
        .await?;
        Ok(())
    }

    async fn patched_paths(&self) -> laravel::Result<Vec<String>> {
        let service = Service::query().find_or_fail(self.service.id).await?;
        Ok(service.patched_paths.map(|paths| paths.to_vec()).unwrap_or_default())
    }
}

enum Reply {
    Ok(String),
    Fail(&'static str),
}

/// A host whose checkout holds no links and no submodules.
fn host(payload: &str) -> Reply {
    if payload.contains(r#""-L""#)
        || (payload.contains(r#""test""#) && payload.contains("/.git\"") && payload.contains(r#""-f""#))
    {
        return Reply::Fail("");
    }
    // A one-node cluster, and an image that is still on the server.
    if payload.contains(r#""info""#) {
        return Reply::Ok(r#"{"LocalNodeState":"active","ControlAvailable":true,"NodeID":"node1"}"#.to_string());
    }
    if payload.contains(r#""image","inspect""#) {
        return Reply::Ok(r#"[{"Id":"sha256:abc"}]"#.to_string());
    }
    if payload.contains(r#""rev-parse""#) {
        return Reply::Ok(BLOB.to_string());
    }
    if payload.contains("State.Status") {
        return Reply::Ok("running|0|healthy".to_string());
    }
    Reply::Ok(String::new())
}

/// Runs a deployment against a stand-in agent and returns every command it was sent.
async fn run(
    f: &Fixture,
    rollback_of: Option<u64>,
    mut reply: impl FnMut(&str) -> Reply,
) -> laravel::Result<(Deployment, Vec<String>)> {
    let queued = create!(Deployment {
        service_id: f.service.id,
        status: DeploymentStatus::Queued,
        rollback_of_id: rollback_of,
    })
    .await?;
    let last = AgentCommand::query()
        .order_by(AgentCommand::id.desc())
        .first()
        .await?
        .map_or(0, |command| command.id);
    let server = f.server.id;
    let agent = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::server_id.eq(server))
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let (code, output) = match reply(&command.payload) {
                    Reply::Ok(output) => (0, output),
                    Reply::Fail(output) => (1, output.to_string()),
                };
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &output).await?;
                update!(command {
                    status: if code == 0 {
                        AgentCommandStatus::Succeeded
                    } else {
                        AgentCommandStatus::Failed
                    },
                    exit_code: Some(code),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        laravel::Result::Ok(())
    };
    let job = DeployService {
        deployment_id: queued.id,
    };
    tokio::select! {
        done = job.handle() => done?,
        stopped = agent => return Err(stopped.expect_err("the agent loop only ends on an error")),
    }
    let commands = AgentCommand::query()
        .filter(AgentCommand::server_id.eq(server) & AgentCommand::id.gt(last))
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| command.payload.into_inner())
        .collect();

    Ok((Deployment::find_or_fail(queued.id).await?, commands))
}

fn position(commands: &[String], needles: &[&str]) -> Option<usize> {
    commands
        .iter()
        .position(|command| needles.iter().all(|needle| command.contains(needle)))
}

/// Whether anything changed a file of the checkout.
fn touched(commands: &[String], checkout: &str) -> Vec<String> {
    commands
        .iter()
        .filter(|command| command.contains(checkout))
        .filter(|command| {
            [r#""dd""#, r#""mkdir""#, r#""rm""#, r#""install""#, r#""mv""#]
                .iter()
                .any(|program| command.contains(program))
        })
        .cloned()
        .collect()
}

#[laravel::test]
async fn patches_are_written_after_checkout_and_before_the_build(_app: Application) -> laravel::Result<()> {
    let f = fixture("order", ServiceKind::App).await?;
    let written = f
        .patch(PatchOperation::Update, "config/app.env", "API_TOKEN=log-secret-value\n")
        .await?;
    f.patch(PatchOperation::Delete, "old.txt", "").await?;
    let mut off = f.patch(PatchOperation::Create, "disabled.txt", "nope").await?;
    update!(off { enabled: false }).await?;

    let (deployment, commands) = run(&f, None, host).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");

    let checkout = position(&commands, &[r#""checkout""#, "FETCH_HEAD"]);
    let folder = position(&commands, &[r#""mkdir""#, &f.file("config")]);
    let target = format!("of={}/config/app.env", f.checkout());
    let write = position(&commands, &[r#""dd""#, &target]);
    let delete = position(&commands, &[r#""rm""#, &f.file("old.txt")]);
    let build = position(&commands, &[r#""build""#]);
    assert!(
        checkout.is_some() && checkout < folder && folder < write,
        "{commands:#?}"
    );
    assert!(delete > checkout && write < build && delete < build, "{commands:#?}");
    assert!(commands[write.unwrap_or_default()].contains("log-secret-value"));
    assert_eq!(position(&commands, &["disabled.txt"]), None);

    assert!(logs.contains("Applying 2 patches"), "{logs}");
    assert!(logs.contains("Patched config/app.env (update, 27 B)"), "{logs}");
    assert!(logs.contains("Patched old.txt (delete)"), "{logs}");
    assert!(!logs.contains("log-secret-value"), "{logs}");

    assert_eq!(deployment.patch_count, 2);
    let snapshot = deployment
        .patches_snapshot
        .as_ref()
        .map(|kept| kept.as_str().to_string());
    let snapshot = snapshot.unwrap_or_default();
    assert!(snapshot.contains("config/app.env") && !snapshot.contains("log-secret-value"));
    assert_eq!(f.patched_paths().await?, ["config/app.env"]);
    assert_eq!(
        ServicePatch::find_or_fail(written.id).await?.base_blob.as_deref(),
        Some(BLOB)
    );
    Ok(())
}

#[laravel::test]
async fn a_symlinked_folder_fails_the_deployment_before_anything_changes(_app: Application) -> laravel::Result<()> {
    let f = fixture("symlink", ServiceKind::App).await?;
    f.patch(PatchOperation::Create, "a-first.txt", "fine").await?;
    f.patch(PatchOperation::Update, "keys/id_rsa", "stolen").await?;
    let linked = f.file("keys");

    let (deployment, commands) = run(&f, None, |payload| {
        if payload.contains(r#""-L""#) && payload.contains(&linked) {
            return Reply::Ok(String::new());
        }
        host(payload)
    })
    .await?;

    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Failed, "{logs}");
    assert!(logs.contains("keys is a symbolic link"), "{logs}");
    assert_eq!(touched(&commands, &format!("{}/", f.checkout())), Vec::<String>::new());
    assert_eq!(position(&commands, &[r#""build""#]), None);
    Ok(())
}

#[laravel::test]
async fn a_patch_inside_a_submodule_is_refused(_app: Application) -> laravel::Result<()> {
    let f = fixture("submodule", ServiceKind::App).await?;
    f.patch(PatchOperation::Update, "vendor/lib/file", "x").await?;
    let marker = f.file("vendor/lib/.git");

    let (deployment, commands) = run(&f, None, |payload| {
        if payload.contains(&marker) {
            return Reply::Ok(String::new());
        }
        host(payload)
    })
    .await?;

    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert!(deployment.logs().await.contains("inside the submodule vendor/lib"));
    assert_eq!(touched(&commands, &format!("{}/", f.checkout())), Vec::<String>::new());
    Ok(())
}

#[laravel::test]
async fn files_of_removed_patches_are_cleared_before_the_checkout(_app: Application) -> laravel::Result<()> {
    let f = fixture("leftover", ServiceKind::App).await?;
    f.written_before(&["extra/added.conf", "linked/file"]).await?;
    let linked = f.file("linked");

    let (deployment, commands) = run(&f, None, |payload| {
        if payload.contains(r#""-L""#) && payload.contains(&linked) {
            return Reply::Ok(String::new());
        }
        host(payload)
    })
    .await?;

    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    let fetched = position(&commands, &[r#""fetch""#]);
    let cleared = position(&commands, &[r#""rm""#, &f.file("extra/added.conf")]);
    let checkout = position(&commands, &[r#""checkout""#]);
    assert!(
        fetched < cleared && cleared.is_some() && cleared < checkout,
        "{commands:#?}"
    );
    assert_eq!(position(&commands, &[r#""rm""#, &f.file("linked/file")]), None);
    assert!(logs.contains("linked/file was not cleared"), "{logs}");
    assert!(f.patched_paths().await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn a_failed_fetch_leaves_patched_files_alone(_app: Application) -> laravel::Result<()> {
    let f = fixture("no-fetch", ServiceKind::App).await?;
    f.written_before(&["added.conf"]).await?;

    let (deployment, commands) = run(&f, None, |payload| {
        if payload.contains(r#""fetch""#) {
            return Reply::Fail("repository not found");
        }
        host(payload)
    })
    .await?;

    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert_eq!(position(&commands, &[r#""rm""#, &f.file("added.conf")]), None);
    assert_eq!(f.patched_paths().await?, ["added.conf"]);
    Ok(())
}

#[laravel::test]
async fn an_upstream_change_is_applied_with_a_warning(_app: Application) -> laravel::Result<()> {
    let f = fixture("drift", ServiceKind::App).await?;
    let mut patch = f.patch(PatchOperation::Update, "app.conf", "mine").await?;
    update!(patch {
        base_blob: Some("2222222222222222222222222222222222222222"),
    })
    .await?;

    let (deployment, commands) = run(&f, None, host).await?;

    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    assert!(logs.contains("Warning: app.conf changed in the repository"), "{logs}");
    assert!(position(&commands, &[r#""dd""#, "app.conf"]).is_some());
    Ok(())
}

#[laravel::test]
async fn compose_patches_land_before_the_adjacent_env_and_are_kept_for_rollback(
    _app: Application,
) -> laravel::Result<()> {
    let mut f = fixture("compose-order", ServiceKind::Compose).await?;
    update!(f.service {
        env_vars_encrypted: Some("NAME=value"),
    })
    .await?;
    f.patch(
        PatchOperation::Update,
        "docker-compose.yml",
        "services: {}\n# patched-compose\n",
    )
    .await?;

    let (deployment, commands) = run(&f, None, host).await?;

    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    let checkout = position(&commands, &[r#""checkout""#]);
    let target = format!("of={}/docker-compose.yml", f.checkout());
    let write = position(&commands, &[r#""dd""#, &target]);
    let env = position(&commands, &[&format!("{}/.env", f.checkout()), "NAME=value"]);
    let up = position(&commands, &[r#""up""#]);
    assert!(
        checkout < write && write.is_some() && write < env && env < up,
        "{commands:#?}"
    );
    assert!(!logs.contains("patched-compose"), "{logs}");

    let snapshot = deployment
        .patches_snapshot
        .as_ref()
        .map(|kept| kept.as_str().to_string());
    assert!(snapshot.is_some_and(|kept| kept.contains("patched-compose")));
    let stored: Vec<String> = db::table("deployments")
        .filter(col("id").eq(deployment.id))
        .pluck(col("patches_snapshot"))
        .await?;
    assert!(!stored[0].contains("patched-compose"), "the snapshot is not encrypted");
    Ok(())
}

#[laravel::test]
async fn a_stack_reads_its_compose_file_after_it_is_patched(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("stack", ServiceKind::Compose).await?;
    update!(f.service {
        compose_type: Some("STACK"),
    })
    .await?;
    update!(f.server {
        swarm_role: Some("manager"),
        swarm_cluster_id: Some("cluster1"),
        swarm_node_id: Some("node1"),
    })
    .await?;
    f.patch(PatchOperation::Update, "docker-compose.yml", "services: {}")
        .await?;

    let (deployment, commands) = run(&f, None, host).await?;

    let target = format!("of={}/docker-compose.yml", f.checkout());
    let write = position(&commands, &[r#""dd""#, &target]);
    // Over the agent the file is read back through a throwaway container.
    let read = position(&commands, &[r#""--entrypoint""#, "docker-compose.yml"]);
    assert!(
        write.is_some() && read.is_some() && write < read,
        "{}\n{commands:#?}",
        deployment.logs().await
    );
    Ok(())
}

#[laravel::test]
async fn a_compose_rollback_applies_the_patches_it_ran_with(_app: Application) -> laravel::Result<()> {
    let f = fixture("rollback", ServiceKind::Compose).await?;
    let mut patch = f.patch(PatchOperation::Update, "app.conf", "version-one").await?;
    let (source, _) = run(&f, None, host).await?;
    assert_eq!(source.status, DeploymentStatus::Succeeded, "{}", source.logs().await);
    let mut source = source;
    update!(source {
        commit_sha: Some("abc123")
    })
    .await?;
    update!(patch {
        content: Some("version-two")
    })
    .await?;
    f.patch(PatchOperation::Create, "later.conf", "added-later").await?;

    let (deployment, commands) = run(&f, Some(source.id), host).await?;

    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    let checkout = position(&commands, &[r#""checkout""#, "abc123"]);
    let write = position(&commands, &[r#""dd""#, "app.conf", "version-one"]);
    assert!(checkout.is_some() && checkout < write, "{commands:#?}");
    assert_eq!(position(&commands, &["version-two"]), None);
    assert_eq!(position(&commands, &["added-later"]), None);
    assert_eq!(deployment.patch_count, 1);
    Ok(())
}

#[laravel::test]
async fn a_failed_compose_deploy_restores_the_previous_patches(_app: Application) -> laravel::Result<()> {
    let f = fixture("restore", ServiceKind::Compose).await?;
    let mut patch = f.patch(PatchOperation::Update, "app.conf", "version-one").await?;
    let (first, _) = run(&f, None, host).await?;
    assert_eq!(first.status, DeploymentStatus::Succeeded, "{}", first.logs().await);
    update!(patch {
        content: Some("version-two")
    })
    .await?;
    f.patch(PatchOperation::Create, "new.conf", "brand-new").await?;

    let mut failed = false;
    let (deployment, commands) = run(&f, None, |payload| {
        if payload.contains(r#""up""#) && !failed {
            failed = true;
            return Reply::Fail("boom");
        }
        if payload.contains(r#""ps""#) {
            return Reply::Ok(RUNNING.to_string());
        }
        host(payload)
    })
    .await?;

    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Failed, "{logs}");
    assert!(logs.contains("previous version was restored"), "{logs}");
    let applied = position(&commands, &[r#""dd""#, "version-two"]).unwrap_or_default();
    let restore = &commands[applied..];
    let cleared = position(restore, &[r#""rm""#, &f.file("new.conf")]);
    let checkout = position(restore, &[r#""checkout""#, BLOB]);
    let rewritten = position(restore, &[r#""dd""#, "version-one"]);
    assert!(
        cleared.is_some() && cleared < checkout && checkout < rewritten,
        "{commands:#?}"
    );
    assert_eq!(deployment.patch_count, 0);
    // Still listed, so the next deployment clears it whatever happened here.
    assert_eq!(f.patched_paths().await?, ["app.conf", "new.conf"]);
    Ok(())
}

#[laravel::test]
async fn an_image_rollback_keeps_the_record_without_touching_the_checkout(_app: Application) -> laravel::Result<()> {
    let f = fixture("image-rollback", ServiceKind::App).await?;
    f.patch(PatchOperation::Update, "app.conf", "x").await?;
    let (source, _) = run(&f, None, host).await?;
    assert_eq!(source.status, DeploymentStatus::Succeeded, "{}", source.logs().await);

    let (deployment, commands) = run(&f, Some(source.id), host).await?;

    assert_eq!(
        deployment.status,
        DeploymentStatus::Succeeded,
        "{}",
        deployment.logs().await
    );
    assert_eq!(position(&commands, &[r#""dd""#, "app.conf"]), None);
    assert_eq!(deployment.patch_count, 1);
    assert!(deployment.patches_snapshot.is_some());
    assert_eq!(f.patched_paths().await?, ["app.conf"]);
    Ok(())
}

/// Patch ids come back in a host's report, so another service's must not be written to.
#[laravel::test]
async fn a_report_cannot_reach_another_services_patch(_app: Application) -> laravel::Result<()> {
    let mine = fixture("blob-mine", ServiceKind::App).await?;
    let theirs = fixture("blob-theirs", ServiceKind::App).await?;
    let patch = theirs.patch(PatchOperation::Create, "a.txt", "x").await?;

    remember_blobs(mine.service.id, vec![(patch.id, "forged".into())]).await?;

    assert_eq!(ServicePatch::find_or_fail(patch.id).await?.base_blob, None);
    Ok(())
}

/// Writing through a committed `.env` link would put the variables wherever it points, as root.
#[laravel::test]
async fn a_committed_env_symlink_is_replaced_instead_of_followed(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("env-link", ServiceKind::Compose).await?;
    update!(f.service {
        env_vars_encrypted: Some("NAME=value"),
    })
    .await?;
    let env = format!("{}/.env", f.checkout());
    let linked = f.file(".env");

    let (deployment, commands) = run(&f, None, |payload| {
        if payload.contains(r#""-L""#) && payload.contains(&linked) {
            return Reply::Ok(String::new());
        }
        host(payload)
    })
    .await?;

    let logs = deployment.logs().await;
    let removed = position(&commands, &[r#""rm""#, &linked]);
    let renamed = position(&commands, &[r#""mv""#, &linked]);
    assert!(removed.is_some() && removed < renamed, "{logs} {commands:#?}");
    let followed = format!("of={env}\"");
    assert!(
        !commands
            .iter()
            .any(|command| command.contains(r#""tee""#) && command.contains(&linked)),
        "{commands:#?}"
    );
    assert!(
        !commands.iter().any(|command| command.contains(&followed)),
        "{commands:#?}"
    );
    Ok(())
}
