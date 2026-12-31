use laravel::auth::{Authenticated, TwoFactor};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::json;

use crate::models::User;

/// The pending setup and recovery codes are secrets, so this sits behind password confirmation.
pub async fn show(Authenticated(user): Authenticated<User>, two_factor: TwoFactor<User>) -> laravel::Result<Page> {
    let setup = match two_factor.pending()? {
        Some(setup) => Some(json!({
            "qrCode": setup.qr_code_svg()?,
            "key": setup.secret(),
        })),
        None => None,
    };
    let recovery_codes = user.two_factor.as_ref().map(|credentials| credentials.recovery_codes());

    Ok(inertia::render(
        "settings/Security",
        props! {
            setup => setup,
            recoveryCodes => recovery_codes,
        },
    ))
}

pub async fn store(two_factor: TwoFactor<User>) -> laravel::Result<Redirect> {
    two_factor.enable().await?;

    Ok(Redirect::back())
}

/// Cancels a pending setup, or turns two-factor authentication off.
pub async fn destroy(two_factor: TwoFactor<User>) -> laravel::Result<Redirect> {
    two_factor.disable().await?;

    Ok(Redirect::back())
}
