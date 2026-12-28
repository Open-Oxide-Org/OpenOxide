use laravel::event::{Event, listener};

use crate::events::{AgentAutoHealed, AgentRecovered, AgentStale, ServerReachable};
use crate::services::notifications::{self, NotificationEvent};

#[listener]
pub async fn notify_agent_stale(event: Event<AgentStale>) {
    let subject = format!("[OpenOxide] Server {} is unreachable", event.server_name);

    notifications::dispatch_alert(event.user_id, NotificationEvent::ServerStatus, &subject, &event.reason).await;
}

#[listener]
pub async fn notify_agent_recovered(event: Event<AgentRecovered>) {
    let subject = format!("[OpenOxide] Server {} is back online", event.server_name);

    notifications::dispatch_alert(
        event.user_id,
        NotificationEvent::ServerStatus,
        &subject,
        "The agent reconnected to the panel.",
    )
    .await;
}

#[listener]
pub async fn notify_server_reachable(event: Event<ServerReachable>) {
    let subject = format!("[OpenOxide] Server {} is back online", event.server_name);

    notifications::dispatch_alert(
        event.user_id,
        NotificationEvent::ServerStatus,
        &subject,
        "The server answers over SSH again.",
    )
    .await;
}

#[listener]
pub async fn notify_agent_auto_healed(event: Event<AgentAutoHealed>) {
    let subject = format!("[OpenOxide] Server {} was repaired", event.server_name);

    notifications::dispatch_alert(
        event.user_id,
        NotificationEvent::ServerStatus,
        &subject,
        "The agent stopped reporting; it was repaired over SSH and reconnected.",
    )
    .await;
}
