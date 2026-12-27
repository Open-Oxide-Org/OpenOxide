//! Alerts the owner when a Swarm cluster loses the majority of its managers, and once more when it
//! is back. Every member is synced each minute, so the alert is held per cluster, not per server.

use laravel::cache;
use laravel::time::ToSpan;
use os::docker::core::types::NodeRole;

use crate::events::ClusterSnapshot;
use crate::models::{InAppNotification, NotificationLevel, Server, SwarmSnapshot};
use crate::services::notifications::{self, NotificationEvent};
use crate::services::swarm;

/// A cluster that stays without quorum is reported again after this long.
const REMINDER_HOURS: i64 = 6;

/// What one read of a cluster says about its Raft quorum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quorum {
    Healthy,
    Lost {
        message: String,
        /// Zero when the read could not count them.
        managers: usize,
    },
    /// The read says nothing either way, so an open alert stays as it is.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuorumAlert {
    Raised,
    Restored,
    Quiet,
}

pub fn quorum_of(snapshot: &ClusterSnapshot) -> Quorum {
    let Some(overview) = snapshot.overview.as_ref() else {
        return Quorum::Unknown;
    };
    // A failed read keeps the previous overview, which may be long out of date.
    if snapshot.error.is_some() || !overview.status.active {
        return Quorum::Unknown;
    }
    if let Some(error) = &overview.nodes_error {
        let no_quorum = swarm::quorum_message(0, 0);
        let prefix = no_quorum.split(':').next().unwrap_or_default();

        return if error.starts_with(prefix) {
            Quorum::Lost {
                message: error.clone(),
                managers: overview.status.managers as usize,
            }
        } else {
            Quorum::Unknown
        };
    }

    let managers: Vec<_> = overview
        .nodes
        .iter()
        .filter(|node| node.role == NodeRole::Manager)
        .collect();
    // A manager promoted moments ago is not yet known to be reachable, which is no reason to alarm.
    let reachable = managers
        .iter()
        .filter(|node| node.reachability.as_deref() != Some("unreachable"))
        .count();
    if managers.is_empty() {
        Quorum::Unknown
    } else if reachable * 2 > managers.len() {
        Quorum::Healthy
    } else {
        Quorum::Lost {
            message: swarm::quorum_message(reachable, managers.len()),
            managers: managers.len(),
        }
    }
}

/// Why an even number of managers is a poor choice: it tolerates no more failures than one fewer.
pub fn even_manager_advice(managers: usize) -> Option<String> {
    if managers == 0 || !managers.is_multiple_of(2) {
        return None;
    }
    let tolerated = (managers - 1) / 2;
    let failures = if tolerated == 1 { "failure" } else { "failures" };

    Some(format!(
        "{managers} managers can tolerate {tolerated} manager {failures}; use an odd number (1, 3, or 5) of managers for quorum resilience."
    ))
}

/// Judges the stored snapshot of `server_id` and notifies its owner when the cluster's state changed.
pub async fn check(server_id: u64) -> laravel::Result<QuorumAlert> {
    let Some(server) = Server::find(server_id).await? else {
        return Ok(QuorumAlert::Quiet);
    };
    let Some(row) = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.eq(server_id))
        .first()
        .await?
    else {
        return Ok(QuorumAlert::Quiet);
    };
    let quorum = quorum_of(&swarm::snapshots::snapshot(row));
    let Some(cluster_id) = server.swarm_cluster_id.as_deref() else {
        return Ok(QuorumAlert::Quiet);
    };
    let key = format!("swarm-quorum-lost:{}:{cluster_id}", server.user_id);

    let (outcome, level, subject, body) = match quorum {
        Quorum::Lost { message, managers } => {
            if !cache::add(&key, true, REMINDER_HOURS.hours()).await? {
                return Ok(QuorumAlert::Quiet);
            }
            let managers = match managers {
                0 => swarm::managers_of(&server).await?.total,
                counted => counted,
            };
            let body = match even_manager_advice(managers) {
                Some(advice) => format!("{message}\n\n{advice}"),
                None => message,
            };

            (
                QuorumAlert::Raised,
                NotificationLevel::Error,
                format!("Swarm cluster of {} lost quorum", server.name),
                body,
            )
        }
        Quorum::Healthy => {
            if cache::pull::<bool>(&key).await?.is_none() {
                return Ok(QuorumAlert::Quiet);
            }

            (
                QuorumAlert::Restored,
                NotificationLevel::Success,
                format!("Swarm cluster of {} has quorum again", server.name),
                "A majority of managers is reachable. Deploys work again.".to_string(),
            )
        }
        Quorum::Unknown => return Ok(QuorumAlert::Quiet),
    };

    let url = format!("/servers/{}/swarm", server.id);
    InAppNotification::push(server.user_id, server.workspace_id, level, &subject, &body, Some(&url)).await;
    notifications::dispatch_alert(
        server.user_id,
        NotificationEvent::ServerStatus,
        &format!("[OpenOxide] {subject}"),
        &body,
    )
    .await;

    Ok(outcome)
}
