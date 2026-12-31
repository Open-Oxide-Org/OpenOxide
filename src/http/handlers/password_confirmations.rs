use laravel::auth::Auth;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::http::dto::auth::PasswordConfirmationForm;
use crate::http::handlers::overview;
use crate::models::User;

#[laravel::auth::page(confirm_password)]
pub async fn create() -> Page {
    inertia::render("auth/ConfirmPassword", props! {})
}

pub async fn store(auth: Auth<User>, Valid(form): Valid<PasswordConfirmationForm>) -> laravel::Result<Redirect> {
    auth.confirm_password(&form.password).await?;

    Ok(Redirect::intended(overview::show, ()))
}
