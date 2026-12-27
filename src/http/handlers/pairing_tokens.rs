//! The panel's "Connect phone" code, for a signed-in browser.

use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::api::pairing::{PairingTokenResource, StorePairingToken};
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StorePairingToken>,
) -> laravel::Result<(StatusCode, Json<PairingTokenResource>)> {
    let pairing = actions::pairing::issue(&user, None, form.scopes).await?;

    Ok((StatusCode::CREATED, Json(pairing)))
}
