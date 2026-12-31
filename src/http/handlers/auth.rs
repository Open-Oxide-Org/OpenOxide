use laravel::auth::Auth;
use laravel::http::StatusCode;
use laravel::inertia::{self, Inertia, props};
use laravel::prelude::*;

use crate::events::{AuditRecorded, AuditResource};
use crate::http::dto::auth::{LoginForm, RegisterForm};
use crate::http::dto::errors::ApiError;
use crate::http::handlers::overview;
use crate::models::User;

#[laravel::auth::page(login)]
pub async fn show_login() -> laravel::Result<Response> {
    if registration_open().await? {
        return Ok(redirect!(show_register).into_response());
    }

    Ok(inertia::render("auth/Login", props! {}).into_response())
}

pub async fn login(auth: Auth<User>, Valid(form): Valid<LoginForm>) -> laravel::Result<Redirect> {
    auth.attempt(&form.email, &form.password)
        .remember(form.remember)
        .await?;

    Ok(Redirect::intended(overview::show, ()))
}

/// Public registration only bootstraps the first account.
async fn registration_open() -> laravel::Result<bool> {
    Ok(!User::has_account().await?)
}

pub async fn show_register() -> laravel::Result<Response> {
    if !registration_open().await? {
        return Ok(redirect!(show_login).into_response());
    }

    Ok(inertia::render("auth/Register", props! {}).into_response())
}

pub async fn register(auth: Auth<User>, Valid(form): Valid<RegisterForm>) -> laravel::Result<Redirect> {
    if !registration_open().await? {
        return Err(ApiError::response(
            StatusCode::FORBIDDEN,
            "registration_closed",
            "Registration is closed.",
        ));
    }

    let user = User::register(&form.name, &form.email, &form.password).await?;

    auth.login(&user).await?;

    AuditRecorded::on(&user, "auth.registered", (AuditResource::User, &user.email)).await;

    Ok(redirect!(overview::show))
}

pub async fn logout(auth: Auth<User>, inertia: Inertia) -> laravel::Result<Redirect> {
    auth.logout().await?;
    inertia.clear_history();

    Ok(redirect!(show_login))
}
