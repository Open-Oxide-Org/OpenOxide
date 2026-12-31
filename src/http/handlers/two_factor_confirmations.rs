use laravel::auth::TwoFactor;
use laravel::prelude::*;

use crate::http::dto::auth::TwoFactorCodeForm;
use crate::models::User;

pub async fn store(two_factor: TwoFactor<User>, Valid(form): Valid<TwoFactorCodeForm>) -> laravel::Result<Redirect> {
    two_factor.confirm(&form.code).await?;

    Ok(Redirect::back().with("status", "Two-factor authentication enabled."))
}
