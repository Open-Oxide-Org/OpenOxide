//! Cluster-wide Swarm administration: quorum recovery, manager autolock, the root CA, task history
//! and the overlay address pool.
//!
//! Every function acts on the manager it is given; callers authorize the user for it first. An
//! unlock key passes through the host agent's command log like any other output.

use std::fmt;
use std::net::Ipv4Addr;
use std::time::Duration;

use os::docker::DockerCli;
use os::docker::handles::swarm::SwarmInitBuilder;
use os::exec::ExecError;

use crate::models::Server;
use crate::services::swarm;

const MANAGER_PORT: u16 = 2377;
/// A peer that does not answer in this time counts as unreachable.
const PEER_TIMEOUT: Duration = Duration::from_secs(10);
const UNLOCK_KEY_PREFIX: &str = "SWMKEY-1-";
const QUORUM_LOST: [&str; 4] = ["does not have a leader", "no leader", "quorum", "code = deadline"];

/// The key that unlocks an autolocked manager after a restart. Never printed by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct UnlockKey(String);

impl UnlockKey {
    pub fn parse(value: &str) -> Result<Self, String> {
        let value = value.trim();
        let valid = value.strip_prefix(UNLOCK_KEY_PREFIX).is_some_and(|rest| {
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || "+/=-".contains(c))
        });
        valid
            .then(|| Self(value.to_string()))
            .ok_or_else(|| format!("That is not a Swarm unlock key; it starts with {UNLOCK_KEY_PREFIX}."))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for UnlockKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnlockKey(..)")
    }
}

/// How long a node certificate stays valid. Docker refuses less than an hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CertExpiry {
    hours: u32,
}

impl CertExpiry {
    pub fn hours(hours: u32) -> Result<Self, String> {
        if hours == 0 {
            return Err("Node certificates must be valid for at least one hour.".to_string());
        }
        Ok(Self { hours })
    }

    fn flag_value(self) -> String {
        format!("{}h", self.hours)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subnet {
    pub network: Ipv4Addr,
    pub prefix: u8,
}

impl fmt::Display for Subnet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.network, self.prefix)
    }
}

/// The ranges Swarm carves overlay subnets from. It can only be chosen when the cluster is created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressPool {
    subnets: Vec<Subnet>,
    mask_length: u8,
}

impl AddressPool {
    pub fn new(subnets: Vec<Subnet>, mask_length: u8) -> Result<Self, String> {
        if subnets.is_empty() {
            return Err("An address pool needs at least one subnet.".to_string());
        }
        if !(8..=29).contains(&mask_length) {
            return Err("The subnet mask length must be between 8 and 29.".to_string());
        }
        for subnet in &subnets {
            if subnet.prefix == 0 || subnet.prefix > mask_length {
                return Err(format!("{subnet} cannot be split into /{mask_length} subnets."));
            }
            let host_bits = u32::MAX.checked_shr(u32::from(subnet.prefix)).unwrap_or(0);
            if u32::from(subnet.network) & host_bits != 0 {
                return Err(format!("{subnet} has host bits set."));
            }
        }
        Ok(Self { subnets, mask_length })
    }

    pub fn apply<'a>(&self, mut init: SwarmInitBuilder<'a>) -> SwarmInitBuilder<'a> {
        for subnet in &self.subnets {
            init = init.default_addr_pool(subnet.to_string());
        }
        init.default_addr_pool_mask_length(self.mask_length)
    }
}

/// [`swarm::init`] with a custom overlay address pool.
pub async fn init_with_address_pool(
    server: &Server,
    advertise: Option<&str>,
    pool: &AddressPool,
) -> Result<(), String> {
    let docker = swarm::docker(server)?;
    let mut init = docker.swarm().init().listen_addr(listen_addr());
    if let Some(addr) = advertise {
        init = init.advertise_addr(addr);
    }
    pool.apply(init)
        .run()
        .await
        .map(drop)
        .map_err(|error| failure(server, &error))
}

/// Turns manager autolock on or off. Turning it on returns the key, which must be shown to the user:
/// without it a restarted manager cannot rejoin.
pub async fn set_autolock(server: &Server, enabled: bool) -> Result<Option<UnlockKey>, String> {
    let docker = swarm::docker(server)?;
    docker
        .swarm()
        .update()
        .autolock(enabled)
        .run()
        .await
        .map_err(|error| failure(server, &error))?;
    if !enabled {
        return Ok(None);
    }
    read_key(server, &docker).await.map(Some)
}

pub async fn unlock_key(server: &Server) -> Result<UnlockKey, String> {
    read_key(server, &swarm::docker(server)?).await
}

pub async fn rotate_unlock_key(server: &Server) -> Result<UnlockKey, String> {
    let key = swarm::docker(server)?
        .swarm()
        .unlock_key()
        .rotate()
        .await
        .map_err(|error| failure(server, &error))?;
    UnlockKey::parse(&key)
}

pub async fn unlock(server: &Server, key: &UnlockKey) -> Result<(), String> {
    swarm::docker(server)?
        .swarm()
        .unlock(key.expose())
        .run()
        .await
        .map(drop)
        .map_err(|error| failure(server, &error))
}

/// Starts a root CA rotation with a generated CA. Docker finishes it in the background as nodes
/// renew their certificates, so a node that is offline holds it open.
pub async fn rotate_ca(server: &Server, expiry: Option<CertExpiry>) -> Result<(), String> {
    let docker = swarm::docker(server)?;
    let mut ca = docker.swarm().ca().rotate().detach();
    if let Some(expiry) = expiry {
        ca = ca.cert_expiry(expiry.flag_value());
    }
    ca.run().await.map(drop).map_err(|error| failure(server, &error))
}

pub async fn set_cert_expiry(server: &Server, expiry: CertExpiry) -> Result<(), String> {
    swarm::docker(server)?
        .swarm()
        .update()
        .cert_expiry(expiry.flag_value())
        .run()
        .await
        .map(drop)
        .map_err(|error| failure(server, &error))
}

/// How many stopped tasks Swarm keeps per service slot.
pub async fn set_task_history_limit(server: &Server, limit: u32) -> Result<(), String> {
    swarm::docker(server)?
        .swarm()
        .update()
        .task_history_limit(limit)
        .run()
        .await
        .map(drop)
        .map_err(|error| failure(server, &error))
}

/// Proof that the user asked for a forced new cluster on this very server: they typed its phrase.
#[derive(Debug)]
pub struct RecoveryConfirmation {
    server_id: u64,
}

impl RecoveryConfirmation {
    pub fn phrase(server: &Server) -> String {
        format!("force new cluster on {}", server.name)
    }

    pub fn check(server: &Server, typed: &str) -> Result<Self, RecoveryError> {
        if typed.trim() == Self::phrase(server) {
            Ok(Self { server_id: server.id })
        } else {
            Err(RecoveryError::NotConfirmed)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RecoveryError {
    NotConfirmed,
    /// Only a manager holds the cluster state a new cluster is made from.
    NotManager,
    /// The cluster, or the side of it another manager sees, can still commit changes.
    Healthy,
    /// Most managers answer, so an election can still succeed.
    MajorityReachable {
        reachable: usize,
        total: usize,
    },
    Remote(String),
}

impl RecoveryError {
    pub fn message(&self) -> String {
        match self {
            Self::NotConfirmed => "Type the confirmation phrase exactly to force a new cluster.".to_string(),
            Self::NotManager => "A new cluster can only be forced from a manager of the old one.".to_string(),
            Self::Healthy => "The cluster still has quorum, so there is nothing to recover.".to_string(),
            Self::MajorityReachable { reachable, total } => format!(
                "{reachable} of {total} managers are reachable, which is a majority. Restart Docker on them instead of forcing a new cluster."
            ),
            Self::Remote(message) => message.clone(),
        }
    }
}

/// The last step of the guard: forcing is only for a cluster that lost most of its managers. A
/// cluster with one manager has no majority to wait for.
pub fn check_lost_majority(reachable: usize, total: usize) -> Result<(), RecoveryError> {
    if total > 1 && reachable * 2 > total {
        return Err(RecoveryError::MajorityReachable { reachable, total });
    }
    Ok(())
}

/// Whether a failed `node ls` says the cluster has no leader, rather than that the host failed.
pub fn is_quorum_loss(stderr: &str) -> bool {
    let stderr = stderr.to_lowercase();
    QUORUM_LOST.iter().any(|needle| stderr.contains(needle))
}

/// What `node ls`, which needs a leader, says about the cluster one manager belongs to.
enum Quorum {
    Held,
    Lost,
}

async fn quorum(docker: &DockerCli) -> Result<Quorum, ExecError> {
    match docker.nodes().list().run_json().await {
        Ok(_) => Ok(Quorum::Held),
        Err(ExecError::CommandFailed { stderr, .. }) if is_quorum_loss(&stderr) => Ok(Quorum::Lost),
        Err(error) => Err(error),
    }
}

/// Rebuilds a cluster that lost quorum from `server`'s copy of the state, leaving it as the only
/// manager. Services and workers are kept. The other old managers must never come back as they are:
/// run `docker swarm leave --force` on each before joining it again.
///
/// Refused while this manager, or any other one of the cluster that answers, still has a leader.
pub async fn force_new_cluster(server: &Server, confirmation: RecoveryConfirmation) -> Result<(), RecoveryError> {
    if confirmation.server_id != server.id {
        return Err(RecoveryError::NotConfirmed);
    }
    if !server.swarm_manager() {
        return Err(RecoveryError::NotManager);
    }
    let docker = swarm::docker(server).map_err(RecoveryError::Remote)?;
    let status = swarm::status(&docker).await.map_err(RecoveryError::Remote)?;
    if !status.active || !status.manager {
        return Err(RecoveryError::NotManager);
    }
    if let Quorum::Held = quorum(&docker)
        .await
        .map_err(|error| RecoveryError::Remote(failure(server, &error)))?
    {
        return Err(RecoveryError::Healthy);
    }
    check_peers(server).await?;

    let advertise = status
        .node_addr
        .clone()
        .or_else(|| swarm::advertise_addr(&server.host, server.public_ip.as_deref()));
    let mut init = docker.swarm().init().force_new_cluster().listen_addr(listen_addr());
    if let Some(addr) = advertise {
        init = init.advertise_addr(addr);
    }
    tracing::warn!(server = server.id, "forcing a new swarm cluster");
    init.run()
        .await
        .map(drop)
        .map_err(|error| RecoveryError::Remote(failure(server, &error)))
}

/// Asks the other managers, including ones marked offline, since that mark can be stale.
async fn check_peers(server: &Server) -> Result<(), RecoveryError> {
    let remote = |error: laravel::Error| RecoveryError::Remote(error.to_string());
    let known = swarm::managers_of(server).await.map_err(remote)?;
    let peers: Vec<Server> = server
        .accessible_peers()
        .await
        .map_err(remote)?
        .into_iter()
        .filter(|peer| {
            peer.id != server.id
                && peer.swarm_manager()
                && server.swarm_cluster_id.is_some()
                && peer.swarm_cluster_id == server.swarm_cluster_id
        })
        .collect();

    let mut reachable = 1;
    for peer in &peers {
        let Ok(docker) = swarm::docker(peer) else { continue };
        let answer = tokio::time::timeout(PEER_TIMEOUT, async {
            if !swarm::status(&docker).await.is_ok_and(|status| status.manager) {
                return None;
            }
            quorum(&docker).await.ok()
        })
        .await;
        match answer {
            Ok(Some(Quorum::Held)) => return Err(RecoveryError::Healthy),
            Ok(Some(Quorum::Lost)) => reachable += 1,
            Ok(None) | Err(_) => {}
        }
    }
    check_lost_majority(reachable, known.total.max(peers.len() + 1))
}

async fn read_key(server: &Server, docker: &DockerCli) -> Result<UnlockKey, String> {
    let key = docker
        .swarm()
        .unlock_key()
        .get()
        .await
        .map_err(|error| failure(server, &error))?;
    UnlockKey::parse(&key).map_err(|_| "Autolock is not enabled on this cluster.".to_string())
}

fn listen_addr() -> String {
    format!("0.0.0.0:{MANAGER_PORT}")
}

fn failure(server: &Server, error: &ExecError) -> String {
    if swarm::agent_refused(error) {
        return swarm::update_agent_message(&server.name);
    }
    tracing::warn!(%error, "swarm administration command failed");
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => swarm::friendly_error(stderr.trim()),
        other => swarm::friendly_error(&other.to_string()),
    }
}
