use agent_grpc::client::Client;
use agent_grpc::sever::LinkCut;
use dashmap::DashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use super::types::Metrics;
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard, oneshot};

pub struct GrpcConn {
    pub client: Client,
    pub replaced: oneshot::Sender<()>,
}

struct GrpcEntry {
    link: u64,
    client: Client,
    replaced: Option<oneshot::Sender<()>>,
}

/// Live `host_runner` links of this web process. Register it once with `app.instance(..)`.
#[derive(Default)]
pub struct AgentRegistry {
    grpc: DashMap<u64, GrpcEntry>,
    metrics: DashMap<u64, Metrics>,
    /// Sockets of this server's tunnels, including replaced ones that open streams keep alive.
    cuts: DashMap<u64, Vec<LinkCut>>,
    next_link: AtomicU64,
    /// Last output frame taken from each running command, so a new link resumes after it.
    resume: DashMap<u64, u64>,
    /// Whether each linked host takes `ApplyUpdate`.
    updatable: DashMap<u64, bool>,
    transitions: DashMap<u64, Arc<Mutex<()>>>,
}

impl AgentRegistry {
    /// Last writer wins: a redialed tunnel replaces the stale one. Returns this link's id, which
    /// `remove_grpc` needs: a host redials under the same instance id, so only the link id tells the
    /// replaced session's teardown apart from the live one it must not touch.
    pub fn register_grpc(&self, server_id: u64, conn: GrpcConn) -> u64 {
        let link = self.next_link.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = GrpcEntry {
            link,
            client: conn.client,
            replaced: Some(conn.replaced),
        };
        if let Some(GrpcEntry {
            replaced: Some(replaced),
            ..
        }) = self.grpc.insert(server_id, entry)
        {
            let _ = replaced.send(());
        }
        link
    }

    /// Held from changing a server's live link until the row and the broadcast say so, so a link that
    /// is closing cannot write `Disconnected` over the one that just replaced it.
    pub async fn transition(&self, server_id: u64) -> OwnedMutexGuard<()> {
        let lock = self.transitions.entry(server_id).or_default().clone();
        lock.lock_owned().await
    }

    pub fn track_link(&self, server_id: u64, cut: LinkCut) {
        let mut cuts = self.cuts.entry(server_id).or_default();
        cuts.retain(|cut| !cut.is_closed());
        cuts.push(cut);
    }

    /// Closes every tunnel of a server whose credential no longer stands, and ends its session.
    pub fn disconnect(&self, server_id: u64) {
        if let Some((_, cuts)) = self.cuts.remove(&server_id) {
            cuts.into_iter().for_each(LinkCut::sever);
        }
        let replaced = self
            .grpc
            .get_mut(&server_id)
            .and_then(|mut entry| entry.replaced.take());
        if let Some(replaced) = replaced {
            let _ = replaced.send(());
        }
    }

    /// Removes the entry only while it still belongs to `link`; a replaced session removes nothing.
    pub fn remove_grpc(&self, server_id: u64, link: u64) -> bool {
        let removed = self.grpc.remove_if(&server_id, |_, entry| entry.link == link).is_some();
        if removed {
            self.metrics.remove(&server_id);
        }
        removed
    }

    pub fn is_connected(&self, server_id: u64) -> bool {
        self.grpc.contains_key(&server_id)
    }

    /// The live gRPC client for a server, if its `host_runner` is connected to this process.
    pub fn grpc_client(&self, server_id: u64) -> Option<Client> {
        self.grpc.get(&server_id).map(|entry| entry.client.clone())
    }

    pub fn record_output_seq(&self, command_id: u64, seq: u64) {
        self.resume.insert(command_id, seq);
    }

    /// `None` when this process has taken no output of the command.
    pub fn output_seq(&self, command_id: u64) -> Option<u64> {
        self.resume.get(&command_id).map(|entry| *entry)
    }

    pub fn forget_output_seq(&self, command_id: u64) {
        self.resume.remove(&command_id);
    }

    pub fn record_updatable(&self, server_id: u64, updatable: bool) {
        self.updatable.insert(server_id, updatable);
    }

    pub fn is_updatable(&self, server_id: u64) -> bool {
        self.is_connected(server_id) && self.updatable.get(&server_id).is_some_and(|entry| *entry)
    }

    pub fn record_metrics(&self, server_id: u64, metrics: Metrics) {
        self.metrics.insert(server_id, metrics);
    }

    pub fn latest_metrics(&self, server_id: u64) -> Option<Metrics> {
        self.metrics.get(&server_id).map(|entry| entry.clone())
    }
}
