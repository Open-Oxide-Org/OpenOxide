use laravel::auth::TwoFactor;
use laravel::prelude::*;

use crate::models::User;

pub async fn store(two_factor: TwoFactor<User>) -> laravel::Result<Redirect> {
    two_factor.regenerate_recovery_codes().await?;

    Ok(Redirect::back().with("status", "New recovery codes generated."))
}
