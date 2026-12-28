//! Recording who opened a shell, and where.

use serde::Serialize;

use crate::events::AuditRecorded;
use crate::models::{Server, Service, User};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum TerminalMode {
    Host,
    Container,
}

pub enum TerminalTarget<'a> {
    Host,
    /// A container picked from the server's Docker list.
    Container(&'a str),
    ServiceContainer(&'a Service, &'a str),
}

#[derive(Serialize)]
struct Opening<'a> {
    mode: TerminalMode,
    server_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    container: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Records an attempt to open a terminal, `error` telling why it did not open. What is typed into
/// the shell and the ticket that attaches to it are never recorded.
pub async fn record(user: &User, server: &Server, target: TerminalTarget<'_>, error: Option<&str>) {
    let (action, category, resource_type, resource_name, mode, service_id, container) = match target {
        TerminalTarget::Host => (
            "server.terminal_opened",
            "infrastructure",
            "server",
            &server.name,
            TerminalMode::Host,
            None,
            None,
        ),
        TerminalTarget::Container(container) => (
            "server.docker_terminal_opened",
            "infrastructure",
            "server",
            &server.name,
            TerminalMode::Container,
            None,
            Some(container),
        ),
        TerminalTarget::ServiceContainer(service, container) => (
            "service.terminal_opened",
            "deployments",
            "service",
            &service.name,
            TerminalMode::Container,
            Some(service.id),
            Some(container),
        ),
    };
    let metadata = serde_json::to_string(&Opening {
        mode,
        server_id: server.id,
        service_id,
        container,
        error: error.map(|error| error.chars().take(500).collect()),
    })
    .ok();

    AuditRecorded::emit(
        user,
        action,
        category,
        resource_type,
        Some(resource_name),
        metadata.as_deref(),
    )
    .await;
}
