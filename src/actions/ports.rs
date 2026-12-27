//! A service's published ports. Callers authorize the service first.

use laravel::model::{create, update};
use laravel::validation::invalid;

use crate::events::AuditRecorded;
use crate::http::dto::services::SaveServicePort;
use crate::models::{AuditChange, Service, ServicePort, User};

fn validate_port(form: &SaveServicePort) -> laravel::Result<()> {
    if !(1..=65535).contains(&form.published_port) {
        invalid!(published_port => "Published port must be between 1 and 65535.");
    }
    if !matches!(form.protocol.as_str(), "TCP" | "UDP") {
        invalid!(protocol => "Protocol must be TCP or UDP.");
    }
    if !(1..=65535).contains(&form.target_port) {
        invalid!(target_port => "Target port must be between 1 and 65535.");
    }
    Ok(())
}

pub async fn create(user: &User, service: &Service, form: &SaveServicePort) -> laravel::Result<ServicePort> {
    validate_port(form)?;

    let port = create!(ServicePort {
        service_id: service.id,
        published_port: form.published_port,
        target_port: form.target_port,
        protocol: &form.protocol,
        publish_mode: &form.publish_mode,
    })
    .await?;

    AuditRecorded::emit(
        user,
        "service.port_added",
        "deployments",
        "service",
        Some(&service.name),
        Some(&format!("{}:{}", form.published_port, form.target_port)),
    )
    .await;

    Ok(port)
}

pub async fn update(user: &User, mut port: ServicePort, form: &SaveServicePort) -> laravel::Result<ServicePort> {
    validate_port(form)?;

    let before = port.clone();
    update!(port {
        published_port: form.published_port,
        target_port: form.target_port,
        protocol: &form.protocol,
        publish_mode: &form.publish_mode,
    })
    .await?;

    AuditRecorded::emit_changed(
        user,
        "service.port_updated",
        "deployments",
        "service_port",
        Some(&format!("{}:{}", form.published_port, form.target_port)),
        None,
        AuditChange::between(&before, &port).await,
    )
    .await;

    Ok(port)
}

pub async fn delete(user: &User, port: ServicePort) -> laravel::Result<()> {
    let summary = format!("{}:{}", port.published_port, port.target_port);
    port.delete().await?;

    AuditRecorded::emit(
        user,
        "service.port_deleted",
        "deployments",
        "service_port",
        Some(&summary),
        None,
    )
    .await;

    Ok(())
}
