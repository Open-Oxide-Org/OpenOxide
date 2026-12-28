//! Unauthenticated: the pairing code claims, and the claim's poll secret collects.

use laravel::http::{HeaderMap, HeaderValue, Json, StatusCode, header};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::api::pairing::{ClaimPairingToken, PairingClaimResource, PairingClaimStatusResource};
use crate::http::middleware::client_ip;

const POLL_SECRET_HEADER: &str = "x-poll-secret";
const NO_STORE: [(header::HeaderName, HeaderValue); 1] =
    [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))];

pub async fn store(
    Valid(input): Valid<ClaimPairingToken>,
) -> laravel::Result<(StatusCode, Json<PairingClaimResource>)> {
    let claim = actions::pairing::claim(input, client_ip()).await?;

    Ok((StatusCode::CREATED, Json(claim)))
}

pub async fn show(
    headers: HeaderMap,
    Params(claim_id): Params<String>,
) -> laravel::Result<([(header::HeaderName, HeaderValue); 1], Json<PairingClaimStatusResource>)> {
    let secret = headers
        .get(POLL_SECRET_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let status = actions::pairing::collect(&claim_id, secret).await?;

    Ok((NO_STORE, Json(status)))
}
