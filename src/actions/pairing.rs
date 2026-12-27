//! Signing a phone in by QR: the code on screen is worthless after one use or two minutes.

use laravel::db::Json;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use url::form_urlencoded;

use crate::events::AuditRecorded;
use crate::http::dto::api::pairing::{PairedDevice, PairingTokenResource};
use crate::http::dto::api_tokens::{TokenUser, TokenWorkspace};
use crate::http::dto::errors::ApiError;
use crate::models::{ApiToken, PairingCode, TokenScope, User, Workspace};
use crate::services::agent::releases;

const CODE_MINUTES: i64 = 2;
const TOKEN_DAYS: i64 = 365;
const CODE_CHARS: usize = 48;
/// Everything the phone app can do. `secrets` is never given to a phone.
const DEFAULT_SCOPES: [TokenScope; 5] = [
    TokenScope::Read,
    TokenScope::Logs,
    TokenScope::Deploy,
    TokenScope::Write,
    TokenScope::Dangerous,
];

/// `issuer` is the API token asking, absent for a signed-in browser. A phone never gets more than
/// its issuer has, or outlives it.
pub async fn issue(
    user: &User,
    issuer: Option<&ApiToken>,
    requested: Option<Vec<TokenScope>>,
) -> laravel::Result<PairingTokenResource> {
    let held = issuer.map_or_else(|| TokenScope::ALL.to_vec(), ApiToken::granted_scopes);
    let mut scopes = match requested {
        Some(scopes) => {
            if scopes.contains(&TokenScope::Secrets) {
                let message = "A paired phone cannot read secrets.";
                return Err(ApiError::fields(message, serde_json::json!({ "scopes": [message] })));
            }
            if let Some(missing) = scopes.iter().find(|scope| !held.contains(scope)) {
                return Err(ApiError::response(
                    StatusCode::FORBIDDEN,
                    "insufficient_scope",
                    format!("This token cannot grant the `{}` scope.", missing.name()),
                ));
            }
            scopes
        }
        None => DEFAULT_SCOPES
            .into_iter()
            .filter(|scope| held.contains(scope))
            .collect(),
    };
    scopes.push(TokenScope::Read);
    scopes.sort();
    scopes.dedup();

    PairingCode::query()
        .filter(PairingCode::expires_at.lt(laravel::now()))
        .delete()
        .await?;
    let workspace = Workspace::active(user).await?;
    let code = laravel::str::random(CODE_CHARS);
    let expires_at: Timestamp = (laravel::now() + CODE_MINUTES.minutes()).into();
    create!(PairingCode {
        user_id: user.id,
        workspace_id: workspace.id(),
        api_token_id: issuer.map(|token| token.id),
        code_hash: ApiToken::hash(&code),
        scopes: Json(scopes.clone()),
        token_expires_at: issuer.and_then(|token| token.expires_at),
        expires_at: expires_at,
    })
    .await?;

    let panel_url = releases::public_url();
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("v", "1")
        .append_pair("url", &panel_url)
        .append_pair("code", &code)
        .finish();

    Ok(PairingTokenResource {
        qr_payload: format!("openoxide://pair?{query}"),
        code,
        panel_url,
        scopes,
        expires_at,
    })
}

fn refused() -> laravel::Error {
    ApiError::response(
        StatusCode::UNAUTHORIZED,
        "invalid_pairing_code",
        "The pairing code is invalid, expired or already used.",
    )
}

pub async fn exchange(code: &str, device_name: &str) -> laravel::Result<PairedDevice> {
    let pairing = PairingCode::query()
        .filter(PairingCode::code_hash.eq(ApiToken::hash(code)))
        .first()
        .await?
        .ok_or_else(refused)?;
    let user = User::find(pairing.user_id).await?.ok_or_else(refused)?;
    let workspace = Workspace::find(pairing.workspace_id).await?.ok_or_else(refused)?;
    if workspace.role_of(user.id).await?.is_none() {
        return Err(refused());
    }
    if let Some(id) = pairing.api_token_id {
        let issuer = ApiToken::find(id).await?.ok_or_else(refused)?;
        if issuer.is_expired() {
            return Err(refused());
        }
    }

    // One conditional write, so of two phones scanning the same code only one is let in.
    let claimed = update!(PairingCode::query().filter(
        PairingCode::id.eq(pairing.id)
            & PairingCode::used_at.is_null()
            & PairingCode::expires_at.gt(laravel::now())
    ) {
        used_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;
    if claimed != 1 {
        return Err(refused());
    }

    let year: Timestamp = (laravel::now() + (TOKEN_DAYS * 24).hours()).into();
    let expires_at = pairing.token_expires_at.map_or(year, |limit| limit.min(year));
    let token = format!("oxo_{}", laravel::str::random(40));
    let record = create!(ApiToken {
        user_id: user.id,
        workspace_id: Some(workspace.id),
        name: device_name,
        prefix: &token[..12],
        token_hash: ApiToken::hash(&token),
        scopes: Some(Json(pairing.scopes.0.clone())),
        expires_at: Some(expires_at),
    })
    .await?;
    AuditRecorded::emit(
        &user,
        "api_token.paired",
        "access",
        "api_token",
        Some(&record.name),
        None,
    )
    .await;

    Ok(PairedDevice {
        token,
        scopes: pairing.scopes.0,
        expires_at: Some(expires_at),
        user: TokenUser {
            id: user.id,
            name: user.name,
            email: user.email,
        },
        workspace: TokenWorkspace {
            id: workspace.id,
            avatar_url: workspace.api_avatar_url(),
            name: workspace.name,
        },
    })
}
