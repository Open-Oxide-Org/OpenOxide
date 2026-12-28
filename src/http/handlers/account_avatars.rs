use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use laravel::auth::Authenticated;
use laravel::http::{Query, StatusCode};
use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::http::dto::settings::AvatarQuery;
use crate::models::User;

/// The URL carries the image's version, so the browser never needs to ask for it again.
const CACHE_VERSIONED: &str = "private, max-age=31536000, immutable";
const CACHE_STALE: &str = "private, no-cache";

/// The signed-in user's own uploaded avatar, which is stored as a data URI.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Query(query): Query<AvatarQuery>,
) -> laravel::Result<laravel::http::Response> {
    let (content_type, bytes) = decode(user.avatar.as_deref()).ok_or_else(ApiError::not_found)?;
    let cache = if query.v.as_deref() == Some(user.avatar_version().as_str()) {
        CACHE_VERSIONED
    } else {
        CACHE_STALE
    };

    Ok((StatusCode::OK, bytes).into_response().with_headers([
        ("content-type", content_type.as_str()),
        ("cache-control", cache),
        // An SVG opened directly must not run anything on the panel's origin.
        (
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; sandbox",
        ),
        ("x-content-type-options", "nosniff"),
    ]))
}

fn decode(avatar: Option<&str>) -> Option<(String, Vec<u8>)> {
    let (head, payload) = avatar?.strip_prefix("data:")?.split_once(',')?;
    let content_type = head.strip_suffix(";base64")?.split(';').next()?;
    if !content_type.starts_with("image/") {
        return None;
    }
    Some((content_type.to_string(), STANDARD.decode(payload).ok()?))
}
