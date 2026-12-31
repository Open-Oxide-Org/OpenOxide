use laravel::auth::TwoFactor;
use laravel::inertia::{self, props};
use laravel::prelude::*;

use crate::http::dto::auth::TwoFactorCodeForm;
use crate::http::handlers::{auth, overview};
use crate::models::User;

#[laravel::auth::page(two_factor_challenge)]
pub async fn create(two_factor: TwoFactor<User>) -> laravel::Result<Response> {
    if two_factor.challenged_user().await?.is_none() {
        return Ok(redirect!(auth::show_login).into_response());
    }

    Ok(inertia::render("auth/TwoFactorChallenge", props! {}).into_response())
}

/// Takes an authenticator or a recovery code. The framework limits attempts per account.
pub async fn store(two_factor: TwoFactor<User>, Valid(form): Valid<TwoFactorCodeForm>) -> laravel::Result<Redirect> {
    two_factor.challenge(&form.code).await?;

    Ok(Redirect::intended(overview::show, ()))
}
