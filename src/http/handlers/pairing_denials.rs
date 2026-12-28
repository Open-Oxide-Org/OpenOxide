//! Turn away the phone that scanned the code.

use laravel::http::Json;
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::api::pairing::PairingStatusResource;
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<PairingStatusResource>> {
    Ok(Json(actions::pairing::deny(&user, id).await?))
}
