//! `GET /api/v1/events`: the web's live updates as a WebSocket for one token's workspace. The
//! broadcasts are addressed to users and servers, so each one is looked up inside the workspace
//! before anything about it is sent.

use std::collections::HashSet;
use std::time::Duration;

use axum::Extension;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::response::Response;
use laravel::auth::Authenticated;
use laravel::context::Context;
use laravel::http::StatusCode;
use serde::Deserialize;
use serde_json::Value;
use tokio::time::{Instant, MissedTickBehavior, interval_at, timeout};

use super::lookup;
use crate::events::DashboardScope;
use crate::http::dto::api::events::{PushedNotification, ServerSample, StreamEvent};
use crate::http::dto::errors::ApiError;
use crate::http::guards::ApiAccess;
use crate::models::{ApiToken, Project, Server, User, Workspace, WorkspaceMember};
use crate::services::realtime::{BroadcastName, Broadcasted, FeedChannel, ReverbFeed};

/// How often the token and membership are checked again, and the client is pinged.
const HEARTBEAT: Duration = Duration::from_secs(30);
/// A client that cannot take a frame for this long is dropped rather than buffered for.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    upgrade: WebSocketUpgrade,
) -> laravel::Result<Response> {
    let workspace_id = Workspace::active(&user).await?.id();
    let feed = ReverbFeed::connect().await.ok_or_else(|| {
        ApiError::response(
            StatusCode::SERVICE_UNAVAILABLE,
            "realtime_unavailable",
            "This panel does not broadcast over Reverb.",
        )
    })??;
    let context = Context::current().ok_or_else(|| laravel::abort(500))?;
    let stream = Stream {
        feed,
        user,
        workspace_id,
        token_id: access.0.id,
        channels: HashSet::new(),
        pending: HashSet::new(),
        ready: false,
    };

    Ok(upgrade.on_upgrade(move |socket| context.scope(stream.run(socket))))
}

struct Stream {
    feed: ReverbFeed,
    /// Pinned to the token's workspace by the guard.
    user: User,
    workspace_id: u64,
    token_id: u64,
    channels: HashSet<FeedChannel>,
    /// Subscriptions Reverb has not confirmed yet.
    pending: HashSet<FeedChannel>,
    ready: bool,
}

/// The fields of `dashboard.invalidated` that say what changed.
#[derive(Deserialize)]
struct Invalidation {
    scope: DashboardScope,
    id: Option<u64>,
}

enum Ending {
    ClientGone,
    /// The token, or its place in the workspace, no longer holds.
    Revoked,
    /// Events may have been missed, so the client has to reconnect and reload.
    Lost,
}

impl Stream {
    async fn run(mut self, mut socket: WebSocket) {
        let (code, reason) = match self.relay(&mut socket).await {
            Ending::ClientGone => return,
            Ending::Revoked => (close_code::POLICY, "access revoked"),
            Ending::Lost => (close_code::RESTART, "reconnect"),
        };
        let frame = CloseFrame {
            code,
            reason: reason.into(),
        };
        let _ = timeout(SEND_TIMEOUT, socket.send(Message::Close(Some(frame)))).await;
    }

    async fn relay(&mut self, socket: &mut WebSocket) -> Ending {
        if !self.subscribe().await {
            return Ending::Lost;
        }
        let mut heartbeat = interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                message = socket.recv() => match message {
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return Ending::ClientGone,
                    Some(Ok(_)) => {}
                },
                broadcast = self.feed.next() => {
                    let Some(broadcast) = broadcast else {
                        return Ending::Lost;
                    };
                    if let Err(ending) = self.receive(socket, broadcast).await {
                        return ending;
                    }
                }
                _ = heartbeat.tick() => {
                    if !self.still_allowed().await {
                        return Ending::Revoked;
                    }
                    if !self.subscribe().await {
                        return Ending::Lost;
                    }
                    let ping = socket.send(Message::Ping(Default::default()));
                    if !matches!(timeout(SEND_TIMEOUT, ping).await, Ok(Ok(()))) {
                        return Ending::ClientGone;
                    }
                }
            }
        }
    }

    async fn receive(&mut self, socket: &mut WebSocket, broadcast: Broadcasted) -> Result<(), Ending> {
        let Broadcasted { channel, name, data } = broadcast;
        let own = channel == FeedChannel::User(self.user.id);
        let event = match (name, channel) {
            (BroadcastName::Subscribed, _) => {
                self.pending.remove(&channel);
                if self.ready || !self.pending.is_empty() {
                    return Ok(());
                }
                self.ready = true;
                Some(StreamEvent::Ready {
                    workspace_id: self.workspace_id,
                })
            }
            (BroadcastName::DashboardInvalidated, FeedChannel::User(_)) => self.changed(data, own).await?,
            (BroadcastName::WorkspaceRevoked, _) if own && !self.still_allowed().await => {
                return Err(Ending::Revoked);
            }
            (BroadcastName::AgentStatus, FeedChannel::Server(id)) => self.server_status(id).await,
            (BroadcastName::AgentMetrics, FeedChannel::Server(id)) => self.server_metrics(id, data).await,
            (BroadcastName::NotificationCreated, _) if own => serde_json::from_value::<PushedNotification>(data)
                .ok()
                .filter(|notification| notification.workspace_id == self.workspace_id)
                .map(StreamEvent::NotificationCreated),
            _ => None,
        };
        let Some(event) = event else {
            return Ok(());
        };
        let Ok(text) = serde_json::to_string(&event) else {
            return Ok(());
        };
        match timeout(SEND_TIMEOUT, socket.send(Message::text(text))).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Ending::ClientGone),
        }
    }

    /// `own` marks the token user's channel, where changes to their access arrive.
    async fn changed(&mut self, data: Value, own: bool) -> Result<Option<StreamEvent>, Ending> {
        let Ok(Invalidation { scope, id }) = serde_json::from_value(data) else {
            return Ok(None);
        };
        if matches!(scope, DashboardScope::Settings) && own && !self.still_allowed().await {
            return Err(Ending::Revoked);
        }
        if matches!(
            scope,
            DashboardScope::Settings | DashboardScope::Projects | DashboardScope::Servers
        ) && !self.subscribe().await
        {
            return Err(Ending::Lost);
        }
        let Some(id) = id else {
            return Ok(None);
        };

        Ok(match scope {
            DashboardScope::Deployments => self.deployment_status(id).await,
            DashboardScope::Services => self.service_status(id).await,
            DashboardScope::Servers => self.server_status(id).await,
            _ => None,
        })
    }

    async fn deployment_status(&self, id: u64) -> Option<StreamEvent> {
        let deployment = lookup::deployment(&self.user, id).await.ok()?;
        let service = lookup::service(&self.user, deployment.service_id).await.ok()?;

        Some(StreamEvent::DeploymentStatus {
            deployment_id: deployment.id,
            service_id: service.id,
            project_id: service.project_id,
            status: deployment.status,
        })
    }

    async fn service_status(&self, id: u64) -> Option<StreamEvent> {
        let service = lookup::service(&self.user, id).await.ok()?;

        Some(StreamEvent::ServiceStatus {
            service_id: service.id,
            project_id: service.project_id,
            status: service.status,
        })
    }

    async fn server_status(&self, id: u64) -> Option<StreamEvent> {
        let server = lookup::server(&self.user, id).await.ok()?;

        Some(StreamEvent::ServerStatus {
            server_id: server.id,
            status: server.shown_status(),
            agent_status: server.agent_status,
        })
    }

    async fn server_metrics(&self, id: u64, data: Value) -> Option<StreamEvent> {
        lookup::server(&self.user, id).await.ok()?;
        let sample: ServerSample = serde_json::from_value(data).ok()?;

        Some(StreamEvent::ServerMetrics(sample))
    }

    async fn still_allowed(&self) -> bool {
        let Ok(Some(token)) = ApiToken::find(self.token_id).await else {
            return false;
        };
        if token.is_expired() {
            return false;
        }
        let Ok(Some(workspace)) = Workspace::find(self.workspace_id).await else {
            return false;
        };

        matches!(workspace.role_of(self.user.id).await, Ok(Some(_)))
    }

    /// Joins whatever channels the workspace's resources now broadcast on.
    async fn subscribe(&mut self) -> bool {
        let wanted = match self.wanted().await {
            Ok(wanted) => wanted,
            Err(error) => {
                tracing::warn!(%error, "Could not list the channels of a live stream");
                return false;
            }
        };
        for channel in wanted {
            if !self.channels.insert(channel) {
                continue;
            }
            self.pending.insert(channel);
            if !self.feed.subscribe(channel).await {
                return false;
            }
        }
        true
    }

    /// Resources broadcast to their owner, who need not be the token's user.
    async fn wanted(&self) -> laravel::Result<HashSet<FeedChannel>> {
        let scope = Workspace::active(&self.user).await?.scope();
        let members = WorkspaceMember::query()
            .filter(WorkspaceMember::workspace_id.eq(self.workspace_id))
            .get()
            .await?;
        let projects = Project::query()
            .filter(crate::in_workspace!(Project, scope))
            .get()
            .await?;
        let servers = Server::query().filter(crate::workspace_servers!(scope)).get().await?;

        let owners = members
            .iter()
            .map(|member| member.user_id)
            .chain(projects.iter().map(|project| project.user_id))
            .chain(servers.iter().map(|server| server.user_id))
            .chain([self.user.id]);
        Ok(owners
            .map(FeedChannel::User)
            .chain(servers.iter().map(|server| FeedChannel::Server(server.id)))
            .collect())
    }
}
