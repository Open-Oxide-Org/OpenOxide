//! The cached Swarm snapshot per server: page loads read it from the database, and at most one
//! sync per server runs at a time. Every finished read is pushed to the owner's sessions.

use laravel::model::{create, update};
use laravel::time::{Dates, Timestamp, ToSpan};
use os::docker::core::types::NodeRole;

use crate::events::{ClusterSnapshot, SwarmServerState, SwarmSnapshotsChanged};
use crate::jobs::SyncSwarm;
use crate::models::{Server, ServerStatus, SwarmSnapshot, Workspace};
use crate::services::{agent, swarm, swarm_workload};

/// A snapshot younger than this is served as it is; no host is asked.
const FRESH_SECONDS: u64 = 25;
/// How long a queued or running sync holds its server; a job that died frees it after this.
const CLAIM_SECONDS: i64 = 90;

/// What asking for a sync did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncRequest {
    /// The snapshot is within its TTL.
    Fresh,
    /// A sync for this server is already queued or running; its result reaches everyone.
    InFlight,
    /// This request queued the sync.
    Queued,
}

impl SyncRequest {
    /// Whether a snapshot is on its way to the clients.
    pub fn pending(self) -> bool {
        self != Self::Fresh
    }
}

pub fn snapshot(row: SwarmSnapshot) -> ClusterSnapshot {
    ClusterSnapshot {
        server_id: row.server_id,
        overview: row.overview(),
        error: row.error,
        synced_at: row.synced_at,
        manager_reachable: true,
    }
}

/// The stored snapshots of `server_ids`, for the ones that have been read at least once.
pub async fn cached(server_ids: &[u64]) -> laravel::Result<Vec<ClusterSnapshot>> {
    let rows = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.is_in(server_ids.to_vec()))
        .get()
        .await?;

    Ok(rows
        .into_iter()
        .filter(|row| row.synced_at.is_some())
        .map(snapshot)
        .collect())
}

/// Queues one sync for `server_id` unless its snapshot is fresh (skipped when `force`) or another sync holds it.
pub async fn request(server_id: u64, force: bool) -> laravel::Result<SyncRequest> {
    let row = row(server_id).await?;
    if !force && row.synced_at.is_some_and(|at| at > agent::seconds_ago(FRESH_SECONDS)) {
        return Ok(SyncRequest::Fresh);
    }

    let until: Timestamp = laravel::now().plus(CLAIM_SECONDS.seconds()).into();
    let free = SwarmSnapshot::sync_until.is_null() | SwarmSnapshot::sync_until.lt(laravel::now());
    let claimed = update!(SwarmSnapshot::query().filter(SwarmSnapshot::id.eq(row.id)).filter(free) {
        sync_until: Some(until),
    })
    .await?;
    if claimed == 0 {
        return Ok(SyncRequest::InFlight);
    }
    SyncSwarm { server_id }.dispatch().await?;

    Ok(SyncRequest::Queued)
}

/// Frees the server for the next sync.
pub async fn release(server_id: u64) -> laravel::Result<()> {
    update!(SwarmSnapshot::query().filter(SwarmSnapshot::server_id.eq(server_id)) {
        sync_until: None::<Timestamp>,
    })
    .await?;

    Ok(())
}

/// Reads the Swarm of each server, stores the results, and pushes them in one broadcast.
pub async fn capture(server_ids: &[u64]) -> laravel::Result<()> {
    capture_with(server_ids, &[]).await
}

/// Like [`capture`], also pushing the stored snapshots of `cached_ids` without asking their hosts.
pub async fn capture_with(server_ids: &[u64], cached_ids: &[u64]) -> laravel::Result<()> {
    let mut owner = None;
    let mut snapshots = Vec::new();
    let mut workspaces: Vec<Option<u64>> = Vec::new();
    for &server_id in server_ids {
        let Some(mut server) = Server::find(server_id).await? else {
            continue;
        };
        owner = Some(server.user_id);
        // The local server shows in every workspace its owner belongs to; any other server in its own.
        let shown_in = if server.is_local == Some(true) {
            Workspace::for_user(server.user_id)
                .await?
                .into_iter()
                .map(|(workspace, ..)| Some(workspace.id))
                .collect()
        } else {
            vec![server.workspace_id]
        };
        for workspace_id in shown_in {
            if !workspaces.contains(&workspace_id) {
                workspaces.push(workspace_id);
            }
        }
        snapshots.push(read(&mut server).await?);
    }
    snapshots.extend(
        cached(cached_ids)
            .await?
            .into_iter()
            .filter(|snapshot| !server_ids.contains(&snapshot.server_id)),
    );
    let Some(user_id) = owner else {
        return Ok(());
    };

    let owned = Server::query()
        .filter(Server::user_id.eq(user_id))
        .order_by(Server::id.asc())
        .get()
        .await?;
    for workspace_id in workspaces {
        let (servers, hidden): (Vec<Server>, Vec<Server>) =
            owned.iter().cloned().partition(|server| shows_in(server, workspace_id));
        let event = SwarmSnapshotsChanged {
            user_id,
            workspace_id,
            snapshots: snapshots
                .iter()
                .filter(|snapshot| servers.iter().any(|server| server.id == snapshot.server_id))
                .cloned()
                .map(|snapshot| annotate(conceal_nodes(snapshot, &hidden), &servers))
                .collect(),
            clusters: swarm::clusters(&servers),
            servers: servers
                .iter()
                .map(|server| SwarmServerState {
                    id: server.id,
                    swarm_role: server.swarm_role.clone(),
                    swarm_state: server.swarm_state.clone(),
                    swarm_node_id: server.swarm_node_id.clone(),
                    swarm_cluster_id: server.swarm_cluster_id.clone(),
                })
                .collect(),
        };
        if let Err(error) = event.dispatch().await {
            tracing::warn!(%error, "Could not broadcast the Swarm snapshot");
        }
    }

    Ok(())
}

/// Drops a node that left `cluster_id` from the owner's stored snapshots of it: with no manager
/// answering, a read cannot. Returns the servers whose snapshot changed.
pub async fn forget_node(user_id: u64, cluster_id: &str, node_id: &str) -> laravel::Result<Vec<u64>> {
    let owned = Server::query().filter(Server::user_id.eq(user_id)).get().await?;
    let rows = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.is_in(owned.iter().map(|server| server.id).collect::<Vec<_>>()))
        .get()
        .await?;
    let mut changed = Vec::new();
    for row in rows {
        let Some(mut overview) = row.overview() else {
            continue;
        };
        if overview.status.cluster_id.as_deref() != Some(cluster_id) {
            continue;
        }
        let Some(index) = overview.nodes.iter().position(|node| node.id == node_id) else {
            continue;
        };
        let node = overview.nodes.remove(index);
        overview.status.nodes = overview.status.nodes.saturating_sub(1);
        if node.role == NodeRole::Manager {
            overview.status.managers = overview.status.managers.saturating_sub(1);
        }
        let state = serde_json::to_string(&overview)?;
        update!(SwarmSnapshot::query().filter(SwarmSnapshot::id.eq(row.id)) {
            state: Some(state.as_str()),
        })
        .await?;
        changed.push(row.server_id);
    }

    Ok(changed)
}

/// Whether a workspace lists `server`: its own, or the owner's local server.
pub fn shows_in(server: &Server, workspace_id: Option<u64>) -> bool {
    server.is_local == Some(true) || server.workspace_id == workspace_id
}

/// A cluster spanning workspaces lists its nodes in each, but a node that is another workspace's
/// server is not shown outside it, so one workspace never names the other's hosts.
pub fn conceal_nodes(mut snapshot: ClusterSnapshot, hidden: &[Server]) -> ClusterSnapshot {
    if let Some(overview) = snapshot.overview.as_mut() {
        let listed = overview.nodes.len();
        overview.nodes.retain(|node| {
            !hidden.iter().any(|server| {
                server.swarm_node_id.as_deref() == Some(node.id.as_str())
                    || server.host == node.addr
                    || server.public_ip.as_deref() == Some(node.addr.as_str())
            })
        });
        swarm_workload::conceal(&mut overview.workloads, &overview.nodes, overview.nodes.len() < listed);
    }

    snapshot
}

/// Adds what the stored state cannot know: the current status of each node's server, and whether the
/// cluster still has a manager that answers. A stored `ready` says nothing about a host gone since.
pub fn annotate(mut snapshot: ClusterSnapshot, servers: &[Server]) -> ClusterSnapshot {
    let answering = servers.iter().find(|server| server.id == snapshot.server_id);
    let cluster_id = snapshot
        .overview
        .as_ref()
        .and_then(|overview| overview.status.cluster_id.clone())
        .or_else(|| answering.and_then(|server| server.swarm_cluster_id.clone()));
    // A server that moved to another cluster must not lend its status to the node it left behind.
    let members: Vec<Server> = servers
        .iter()
        .filter(|server| server.swarm_cluster_id.is_none() || server.swarm_cluster_id == cluster_id)
        .cloned()
        .collect();

    let mut managers = members
        .iter()
        .filter(|server| cluster_id.is_some() && server.swarm_cluster_id == cluster_id && server.swarm_manager())
        .peekable();
    let all_managers_offline =
        managers.peek().is_some() && managers.all(|server| server.status == ServerStatus::Offline);
    let read_failed = snapshot.error.is_some()
        || snapshot
            .overview
            .as_ref()
            .is_some_and(|overview| overview.nodes_error.is_some());
    // A failed read only speaks for the server that was asked; another registered manager may still answer.
    let another_manager = members.iter().any(|server| {
        server.id != snapshot.server_id
            && cluster_id.is_some()
            && server.swarm_cluster_id == cluster_id
            && server.swarm_manager()
            && server.status == ServerStatus::Online
    });
    snapshot.manager_reachable = !all_managers_offline && (!read_failed || another_manager);

    if let Some(overview) = snapshot.overview.as_mut() {
        for node in &mut overview.nodes {
            node.server_status = answering
                .filter(|_| node.current)
                .or_else(|| swarm::registered_server(&members, node))
                .map(|server| server.status);
        }
    }

    snapshot
}

async fn read(server: &mut Server) -> laravel::Result<ClusterSnapshot> {
    let row = row(server.id).await?;
    let outcome = swarm::overview(server).await;
    if let Ok(overview) = &outcome
        && overview.status.manager
        && let Err(error) = swarm::link_members(server, &overview.nodes).await
    {
        tracing::warn!(server = server.id, %error, "swarm nodes were not linked to servers");
    }
    let now: Timestamp = laravel::now().into();
    let error = outcome.as_ref().err().cloned();
    let query = SwarmSnapshot::query().filter(SwarmSnapshot::id.eq(row.id));
    // An unreachable host keeps its last good overview and only records why the read failed. The
    // column is left alone, as a node may have left while the host was being asked.
    match outcome.ok().and_then(|overview| serde_json::to_string(&overview).ok()) {
        Some(state) => {
            update!(query {
                state: Some(state.as_str()),
                error: error.as_deref(),
                synced_at: Some(now),
            })
            .await?
        }
        None => {
            update!(query {
                error: error.as_deref(),
                synced_at: Some(now),
            })
            .await?
        }
    };

    Ok(snapshot(self::row(server.id).await?))
}

async fn row(server_id: u64) -> laravel::Result<SwarmSnapshot> {
    if let Some(row) = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.eq(server_id))
        .first()
        .await?
    {
        return Ok(row);
    }
    // A concurrent first visit may insert the row first; the unique index keeps one and the loser reads it.
    let _ = create!(SwarmSnapshot { server_id }).await;

    SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.eq(server_id))
        .first()
        .await?
        .ok_or_else(|| laravel::Error::msg("the Swarm snapshot row could not be created"))
}
