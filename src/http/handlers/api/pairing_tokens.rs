use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::api::pairing::{PairingTokenResource, StorePairingToken};
use crate::http::guards::ApiAccess;
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Extension(ApiAccess(token)): Extension<ApiAccess>,
    Valid(form): Valid<StorePairingToken>,
) -> laravel::Result<(StatusCode, Json<PairingTokenResource>)> {
    let pairing = actions::pairing::issue(&user, Some(&token), form.scopes).await?;

    Ok((StatusCode::CREATED, Json(pairing)))
}
