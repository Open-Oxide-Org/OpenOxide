use laravel::prelude::*;

use crate::actions;
use crate::events::AuditRecorded;
use crate::models::{AuditChange, Certificate, CertificatePolicy, User};

pub async fn store(Authenticated(user): Authenticated<User>, certificate: Certificate) -> laravel::Result<Redirect> {
    user.authorize(CertificatePolicy::update, &certificate).await?;
    if !certificate.is_self_signed() {
        laravel::validation::invalid!(
            source => "Only self-signed certificates can be renewed here. Replace this one with a new PEM pair."
        );
    }
    let before = certificate.clone();

    actions::certificates::regenerate(certificate).await?;
    let renewed = Certificate::find_or_fail(before.id).await?;

    AuditRecorded::emit_changed(
        &user,
        "certificate.renewed",
        "infrastructure",
        "certificate",
        Some(&renewed.name),
        None,
        AuditChange::between(&before, &renewed).await,
    )
    .await;

    Ok(Redirect::back().with("status", "Certificate renewed."))
}
