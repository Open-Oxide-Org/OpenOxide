use laravel::prelude::*;

use crate::actions;
use crate::events::AuditRecorded;
use crate::models::{Certificate, CertificatePolicy, User};

pub async fn store(Authenticated(user): Authenticated<User>, certificate: Certificate) -> laravel::Result<Redirect> {
    user.authorize(CertificatePolicy::update, &certificate).await?;
    if certificate.server_id.is_none() {
        laravel::validation::invalid!(server_id => "Choose a server to install this certificate on.");
    }

    actions::certificates::queue_install(certificate.id).await?;
    let target = serde_json::json!({ "server_id": certificate.server_id }).to_string();
    AuditRecorded::emit(
        &user,
        "certificate.install_requested",
        "infrastructure",
        "certificate",
        Some(&certificate.name),
        Some(&target),
    )
    .await;

    Ok(Redirect::back().with("status", "Certificate installation queued."))
}
