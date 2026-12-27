//! Unauthenticated: the pairing code in the body is the credential.

use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::api::pairing::{ExchangePairingToken, PairedDevice};

pub async fn store(Valid(input): Valid<ExchangePairingToken>) -> laravel::Result<(StatusCode, Json<PairedDevice>)> {
    let paired = actions::pairing::exchange(&input.code, &input.device_name).await?;

    Ok((StatusCode::CREATED, Json(paired)))
}
