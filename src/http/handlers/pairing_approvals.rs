//! Allow the phone that scanned the code.

use laravel::http::Json;
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::api::pairing::{PairingStatusResource, StorePairingApproval};
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<StorePairingApproval>,
) -> laravel::Result<Json<PairingStatusResource>> {
    Ok(Json(actions::pairing::approve(&user, id, form.scopes).await?))
}
