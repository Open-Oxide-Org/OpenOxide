use std::sync::{Arc, Mutex};

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerStatus, User};
use app::services::log_files::{self, LogKind};
use app::services::swarm::admin::{
    AddressPool, CertExpiry, Ipv4Net, RecoveryConfirmation, RecoveryError, UnlockKey, check_lost_majority,
    force_new_cluster, is_quorum_loss, rotate_ca, set_autolock,
};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::docker::DockerCli;
use os::docker::api::{map_cli_args, patch_swarm_spec};

const MANAGER: &str = r#"{"LocalNodeState":"active","ControlAvailable":true,"NodeID":"m","NodeAddr":"10.0.0.2"}"#;
const NO_LEADER: &str =
    "Error response from daemon: rpc error: code = Unknown desc = The swarm does not have a leader.";
const KEY: &str = concat!("SWMKEY-1-", "not-a-real-unlock-key");

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}

#[test]
fn swarm_update_is_not_mapped_without_the_current_version() {
    assert!(map_cli_args(&args("swarm update --task-history-limit 3")).is_none());
}

#[test]
fn swarm_update_flags_reach_their_spec_fields() {
    let mut spec = serde_json::json!({"Raft": {"SnapshotInterval": 10000}});

    patch_swarm_spec(
        &mut spec,
        &args("swarm update --autolock=true --task-history-limit 3 --cert-expiry 2h"),
    )
    .unwrap();

    assert_eq!(spec["EncryptionConfig"]["AutoLockManagers"], true);
    assert_eq!(spec["Orchestration"]["TaskHistoryRetentionLimit"], 3);
    assert_eq!(spec["CAConfig"]["NodeCertExpiry"], 7_200_000_000_000_u64);
    assert_eq!(spec["Raft"]["SnapshotInterval"], 10000);
    assert!(patch_swarm_spec(&mut spec, &args("swarm update --cert-expiry soon")).is_err());
}

#[test]
fn swarm_init_sends_every_address_pool() {
    let request = map_cli_args(&args(
        "swarm init --default-addr-pool 10.20.0.0/16 --default-addr-pool 10.30.0.0/16",
    ))
    .unwrap();

    assert_eq!(
        request.body.unwrap()["DefaultAddrPool"],
        serde_json::json!(["10.20.0.0/16", "10.30.0.0/16"])
    );
}

#[test]
fn an_address_pool_is_checked_and_added_to_init() {
    let subnet = |network: [u8; 4], prefix| Ipv4Net::new(network.into(), prefix).unwrap();
    assert!(AddressPool::new(vec![], 24).is_err());
    assert!(AddressPool::new(vec![subnet([10, 20, 0, 0], 16)], 30).is_err());
    assert!(AddressPool::new(vec![subnet([10, 20, 0, 0], 26)], 24).is_err());
    assert!(AddressPool::new(vec![subnet([10, 20, 0, 1], 16)], 24).is_err());
    assert_eq!(
        AddressPool::new(vec![subnet([10, 0, 0, 0], 8), subnet([10, 20, 0, 0], 16)], 24)
            .map_err(|error| error.to_string()),
        Err("10.20.0.0/16 overlaps 10.0.0.0/8.".to_string())
    );

    let pool = AddressPool::new(vec![subnet([10, 20, 0, 0], 16)], 24).unwrap();
    let cli = DockerCli::new_local();
    assert_eq!(
        os::exec::script::IntoCommand::build_str(&pool.apply(cli.swarm().init())),
        "docker swarm init --default-addr-pool 10.20.0.0/16 --default-addr-pool-mask-length 24"
    );
}

#[test]
fn keys_and_expiries_are_validated_and_keys_are_not_printed() {
    assert!(CertExpiry::hours(0).is_err());
    assert!(UnlockKey::parse("").is_err());
    assert!(UnlockKey::parse("--rotate").is_err());
    let key = UnlockKey::parse(&format!("{KEY}\n")).unwrap();
    assert_eq!(key.expose(), KEY);
    assert_eq!(format!("{key:?}"), "UnlockKey(..)");
}

#[test]
fn recovery_needs_a_lost_majority_and_a_missing_leader() {
    assert!(check_lost_majority(1, 1).is_ok());
    assert!(check_lost_majority(1, 3).is_ok());
    assert!(check_lost_majority(1, 2).is_ok());
    assert_eq!(
        check_lost_majority(2, 3),
        Err(RecoveryError::MajorityReachable { reachable: 2, total: 3 })
    );
    assert!(is_quorum_loss(NO_LEADER));
    assert!(!is_quorum_loss("Cannot connect to the Docker daemon"));
}

async fn manager(owner: &User, name: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: "10.0.0.2",
    })
    .await?;
    update!(server {
        transport: app::models::ServerTransport::Agent,
        status: ServerStatus::Online,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_node_id: Some(name),
        swarm_cluster_id: Some("cluster-a"),
    })
    .await?;
    Server::find_or_fail(server.id).await
}

async fn owner() -> laravel::Result<User> {
    create!(User {
        name: "Swarm",
        email: "admin@example.com",
        password: "password123",
    })
    .await
}

/// Runs `work` while answering each command the panel sends: `reply` gets the command and returns
/// its exit code and output. Returns the result with every command seen.
async fn host<T>(
    work: impl Future<Output = T>,
    reply: fn(&str) -> (i32, &'static str),
) -> laravel::Result<(T, Vec<String>)> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answer = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let sent = command.payload.clone().into_inner();
                let (code, output) = reply(&sent);
                seen.lock().unwrap().push(sent);
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, output).await?;
                let status = if code == 0 {
                    AgentCommandStatus::Succeeded
                } else {
                    AgentCommandStatus::Failed
                };
                update!(command {
                    status: status,
                    exit_code: Some(code),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    let result = tokio::select! {
        result = work => result,
        stopped = answer => {
            stopped?;
            unreachable!()
        }
    };
    let seen = seen.lock().unwrap().clone();
    Ok((result, seen))
}

fn healthy(command: &str) -> (i32, &'static str) {
    if command.contains(r#""info""#) {
        (0, MANAGER)
    } else {
        (0, "")
    }
}

fn leaderless(command: &str) -> (i32, &'static str) {
    if command.contains(r#""info""#) {
        (0, MANAGER)
    } else if command.contains(r#""node""#) {
        (1, NO_LEADER)
    } else {
        (0, "")
    }
}

#[laravel::test]
async fn a_wrong_phrase_confirms_nothing(_app: Application) -> laravel::Result<()> {
    let server = manager(&owner().await?, "m1").await?;

    let refused = RecoveryConfirmation::check(&server, "yes").unwrap_err();

    assert_eq!(refused, RecoveryError::NotConfirmed);
    Ok(())
}

#[laravel::test]
async fn a_cluster_with_quorum_is_never_forced(_app: Application) -> laravel::Result<()> {
    let server = manager(&owner().await?, "m1").await?;
    let confirmation = RecoveryConfirmation::check(&server, &RecoveryConfirmation::phrase(&server)).unwrap();

    let (result, sent) = host(force_new_cluster(&server, confirmation), healthy).await?;

    assert_eq!(result, Err(RecoveryError::Healthy));
    assert!(!sent.iter().any(|command| command.contains("--force-new-cluster")));
    Ok(())
}

#[laravel::test]
async fn a_leaderless_cluster_is_rebuilt_from_the_confirmed_manager(_app: Application) -> laravel::Result<()> {
    let server = manager(&owner().await?, "m1").await?;
    let confirmation = RecoveryConfirmation::check(&server, &RecoveryConfirmation::phrase(&server)).unwrap();

    let (result, sent) = host(force_new_cluster(&server, confirmation), leaderless).await?;

    assert_eq!(result, Ok(()));
    let forced = sent.last().unwrap();
    assert!(
        forced.contains("--force-new-cluster") && forced.contains("10.0.0.2"),
        "{forced}"
    );
    Ok(())
}

#[laravel::test]
async fn autolock_returns_the_key_and_ca_rotation_does_not_wait(_app: Application) -> laravel::Result<()> {
    fn reply(command: &str) -> (i32, &'static str) {
        if command.contains(r#""unlock-key""#) {
            (0, KEY)
        } else {
            (0, "")
        }
    }
    let server = manager(&owner().await?, "m1").await?;

    let (key, sent) = host(set_autolock(&server, true), reply).await?;
    assert_eq!(key.unwrap().unwrap().expose(), KEY);
    assert!(sent[0].contains("--autolock=true"), "{}", sent[0]);

    let (rotated, sent) = host(rotate_ca(&server, Some(CertExpiry::hours(720).unwrap())), reply).await?;
    assert_eq!(rotated, Ok(()));
    assert!(sent[0].contains("--rotate") && sent[0].contains("--detach") && sent[0].contains("720h"));
    Ok(())
}

fn refuses_removal_of_a_node_already_gone(command: &str) -> (i32, &'static str) {
    if command.contains(r#""rm""#) {
        (1, "node ghost is not down and can't be removed")
    } else {
        (0, "")
    }
}

#[laravel::test]
async fn a_left_node_that_is_no_longer_listed_is_not_retried(_app: Application) -> laravel::Result<()> {
    let server = manager(&owner().await?, "m1").await?;
    let docker = app::services::swarm::docker(&server).unwrap();

    let ((), seen) = host(
        app::services::swarm::forget_left_node(&docker, "ghost"),
        refuses_removal_of_a_node_already_gone,
    )
    .await?;

    assert_eq!(seen.iter().filter(|command| command.contains(r#""rm""#)).count(), 1);
    Ok(())
}
