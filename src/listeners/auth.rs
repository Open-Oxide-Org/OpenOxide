//! Sign-ins, sign-outs and emailed password resets, recorded from the framework's authentication
//! events. None of them carries a password, a reset token or a two-factor code.

use laravel::auth::events::{
    LoggedIn, LoggedOut, LoginFailed, PasswordReset, PasswordResetLinkSent, RecoveryCodeUsed, RecoveryCodesGenerated,
    TwoFactorDisabled, TwoFactorEnabled, TwoFactorFailed,
};
use laravel::event::{Event, listener};

use crate::events::{AuditRecorded, AuditResource};
use crate::models::User;

async fn record(user: &User, action: &str, metadata: Option<&str>) {
    AuditRecorded::on(user, action, (AuditResource::User, &user.email))
        .maybe_detail(metadata)
        .await;
}

#[listener]
pub async fn record_login(event: Event<LoggedIn<User>>) {
    record(&event.user, "auth.login", None).await;
}

#[listener]
pub async fn record_logout(event: Event<LoggedOut<User>>) {
    record(&event.user, "auth.logout", None).await;
}

/// An unknown address has no account to file it under, and what was typed may be a password.
#[listener]
pub async fn record_failed_login(event: Event<LoginFailed<User>>) {
    if let Some(user) = &event.user {
        record(user, "auth.login_failed", None).await;
    }
}

#[listener]
pub async fn record_password_reset_request(event: Event<PasswordResetLinkSent<User>>) {
    record(&event.user, "account.password_reset_requested", None).await;
}

#[listener]
pub async fn record_password_reset(event: Event<PasswordReset<User>>) {
    record(
        &event.user,
        "account.password_reset",
        Some("Reset from an emailed link"),
    )
    .await;
}

#[listener]
pub async fn record_two_factor_enabled(event: Event<TwoFactorEnabled<User>>) {
    record(&event.user, "account.two_factor_enabled", None).await;
}

#[listener]
pub async fn record_two_factor_disabled(event: Event<TwoFactorDisabled<User>>) {
    record(&event.user, "account.two_factor_disabled", None).await;
}

#[listener]
pub async fn record_recovery_codes_generated(event: Event<RecoveryCodesGenerated<User>>) {
    record(&event.user, "account.recovery_codes_generated", None).await;
}

#[listener]
pub async fn record_recovery_code_used(event: Event<RecoveryCodeUsed<User>>) {
    let remaining = format!("{} recovery codes left", event.remaining);
    record(&event.user, "auth.recovery_code_used", Some(&remaining)).await;
}

#[listener]
pub async fn record_two_factor_failed(event: Event<TwoFactorFailed<User>>) {
    record(&event.user, "auth.two_factor_failed", None).await;
}
