use agent_proto::AgentClient;
use agent_proto::transport::CloseCode;
use dashmap::DashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use super::types::Metrics;
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard, oneshot};

pub struct Link {
    pub client: AgentClient,
    pub replaced: oneshot::Sender<()>,
}

struct Entry {
    link: u64,
    client: AgentClient,
    replaced: Option<oneshot::Sender<()>>,
}

/// Live `openoxide-host` links of this web process. Register it once with `app.instance(..)`.
#[derive(Default)]
pub struct AgentRegistry {
    links: DashMap<u64, Entry>,
    metrics: DashMap<u64, Metrics>,
    /// Connections of this server's links, including replaced ones that open streams keep alive.
    connections: DashMap<u64, Vec<AgentClient>>,
    next_link: AtomicU64,
    /// Last output frame taken from each running command, so a new link resumes after it.
    resume: DashMap<u64, u64>,
    /// Whether each linked host takes `ApplyUpdate`.
    updatable: DashMap<u64, bool>,
    transitions: DashMap<u64, Arc<Mutex<()>>>,
}

impl AgentRegistry {
    /// Last writer wins: a redialed host replaces the stale link. Returns this link's id, which
    /// `remove` needs: a host redials under the same instance id, so only the link id tells the
    /// replaced session's teardown apart from the live one it must not touch.
    pub fn register(&self, server_id: u64, conn: Link) -> u64 {
        let link = self.next_link.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut connections = self.connections.entry(server_id).or_default();
            connections.retain(|client| !client.is_closed());
            connections.push(conn.client.clone());
        }
        let entry = Entry {
            link,
            client: conn.client,
            replaced: Some(conn.replaced),
        };
        if let Some(Entry {
            replaced: Some(replaced),
            ..
        }) = self.links.insert(server_id, entry)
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

    /// Closes every connection of a server whose credential no longer stands, and ends its session.
    pub fn disconnect(&self, server_id: u64) {
        if let Some((_, clients)) = self.connections.remove(&server_id) {
            clients.iter().for_each(|client| client.close(CloseCode::Unauthorized));
        }
        let replaced = self
            .links
            .get_mut(&server_id)
            .and_then(|mut entry| entry.replaced.take());
        if let Some(replaced) = replaced {
            let _ = replaced.send(());
        }
    }

    /// Removes the entry only while it still belongs to `link`; a replaced session removes nothing.
    pub fn remove(&self, server_id: u64, link: u64) -> bool {
        let removed = self
            .links
            .remove_if(&server_id, |_, entry| entry.link == link)
            .is_some();
        if removed {
            self.metrics.remove(&server_id);
        }
        removed
    }

    pub fn is_connected(&self, server_id: u64) -> bool {
        self.links.contains_key(&server_id)
    }

    /// The live client for a server, if its host is connected to this process.
    pub fn client(&self, server_id: u64) -> Option<AgentClient> {
        self.links.get(&server_id).map(|entry| entry.client.clone())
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
