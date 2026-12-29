//! Signing a phone in by QR: the code on screen is worthless after one use or two minutes.

use laravel::db::Json;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use url::form_urlencoded;

use crate::events::{AuditRecorded, AuditResource, PairingChanged};
use crate::http::dto::api::pairing::{
    ClaimPairingToken, PairedDevice, PairingClaimResource, PairingClaimStatusResource, PairingStatusResource,
    PairingTokenResource,
};
use crate::http::dto::api_tokens::{TokenUser, TokenWorkspace};
use crate::http::dto::errors::ApiError;
use crate::models::{ApiToken, PairingCode, PairingStatus, TokenScope, User, Workspace};
use crate::services::agent::releases;

const CODE_MINUTES: i64 = 2;
const PREFIX_CHARS: usize = 12;
const TOKEN_CHARS: usize = 40;
const NAME_CHARS: usize = 80;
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

    discard_expired().await?;
    let workspace = Workspace::active(user).await?;
    let code = laravel::str::random(CODE_CHARS);
    let expires_at: Timestamp = (laravel::now() + CODE_MINUTES.minutes()).into();
    let pairing = create!(PairingCode {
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
        id: pairing.id,
        qr_payload: format!("openoxide://pair?{query}"),
        code,
        panel_url,
        scopes,
        expires_at,
    })
}

async fn changed(pairing: &PairingCode) {
    let event = PairingChanged {
        user_id: pairing.user_id,
        id: pairing.id,
    };
    if let Err(error) = event.dispatch().await {
        tracing::warn!(%error, "Could not broadcast the pairing change");
    }
}

fn refused() -> laravel::Error {
    ApiError::response(
        StatusCode::UNAUTHORIZED,
        "invalid_pairing_code",
        "The pairing code is invalid, expired or already used.",
    )
}

/// The code's owner and workspace, if both may still sign a phone in.
async fn grantor(pairing: &PairingCode) -> laravel::Result<Option<(User, Workspace)>> {
    let Some(user) = User::find(pairing.user_id).await? else {
        return Ok(None);
    };
    let Some(workspace) = Workspace::find(pairing.workspace_id).await? else {
        return Ok(None);
    };
    if workspace.role_of(user.id).await?.is_none() {
        return Ok(None);
    }
    if let Some(id) = pairing.api_token_id {
        if ApiToken::find(id).await?.is_none_or(|issuer| issuer.is_expired()) {
            return Ok(None);
        }
    }

    Ok(Some((user, workspace)))
}

async fn by_code(code: &str) -> laravel::Result<PairingCode> {
    PairingCode::query()
        .filter(PairingCode::code_hash.eq(ApiToken::hash(code)))
        .first()
        .await?
        .ok_or_else(refused)
}

fn token_limit(pairing: &PairingCode) -> Timestamp {
    let year: Timestamp = (laravel::now() + (TOKEN_DAYS * 24).hours()).into();
    pairing.token_expires_at.map_or(year, |limit| limit.min(year))
}

fn window() -> Timestamp {
    (laravel::now() + CODE_MINUTES.minutes()).into()
}

/// A token approved for a phone that never collected it opens nothing, so it goes.
async fn discard_undelivered(pairing: &PairingCode) -> laravel::Result<()> {
    if pairing.status == PairingStatus::Approved
        && let Some(id) = pairing.issued_token_id
    {
        ApiToken::query().filter(ApiToken::id.eq(id)).delete().await?;
    }
    Ok(())
}

async fn discard_expired() -> laravel::Result<()> {
    let expired = PairingCode::query()
        .filter(PairingCode::expires_at.lt(laravel::now()))
        .get()
        .await?;
    for pairing in &expired {
        discard_undelivered(pairing).await?;
    }
    PairingCode::query()
        .filter(PairingCode::expires_at.lt(laravel::now()))
        .delete()
        .await?;
    Ok(())
}

/// The one-step trade of app versions that predate approval.
pub async fn exchange(code: &str, device_name: &str) -> laravel::Result<PairedDevice> {
    let pairing = by_code(code).await?;
    let (user, workspace) = grantor(&pairing).await?.ok_or_else(refused)?;

    // One conditional write, so of two phones scanning the same code only one is let in.
    let used = update!(PairingCode::query().filter(
        PairingCode::id.eq(pairing.id)
            & PairingCode::used_at.is_null()
            & PairingCode::expires_at.gt(laravel::now())
    ) {
        used_at: Some(laravel::now()),
        status: PairingStatus::Consumed,
        device_name: Some(device_name),
        updated_at: laravel::now(),
    })
    .await?;
    if used != 1 {
        return Err(refused());
    }
    changed(&pairing).await;

    let expires_at = token_limit(&pairing);
    let token = format!("oxo_{}", laravel::str::random(TOKEN_CHARS));
    let record = create!(ApiToken {
        user_id: user.id,
        workspace_id: Some(workspace.id),
        name: device_name,
        prefix: &token[..PREFIX_CHARS],
        token_hash: ApiToken::hash(&token),
        scopes: Some(Json(pairing.scopes.0.clone())),
        expires_at: Some(expires_at),
    })
    .await?;
    audit(&user, "api_token.paired", &record.name).await;

    Ok(paired(token, pairing.scopes.0, expires_at, user, workspace))
}

async fn audit(user: &User, action: &str, device_name: &str) {
    AuditRecorded::on(user, action, (AuditResource::ApiToken, &device_name)).await;
}

fn paired(
    token: String,
    scopes: Vec<TokenScope>,
    expires_at: Timestamp,
    user: User,
    workspace: Workspace,
) -> PairedDevice {
    PairedDevice {
        token,
        scopes,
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
    }
}

/// A phone says who it is and waits; the code is spent, and no token exists yet.
pub async fn claim(input: ClaimPairingToken, ip: Option<String>) -> laravel::Result<PairingClaimResource> {
    let pairing = by_code(&input.code).await?;
    grantor(&pairing).await?.ok_or_else(refused)?;

    let claim_id = laravel::str::random(32);
    let poll_secret = laravel::str::random(CODE_CHARS);
    let expires_at = window();
    let claimed = update!(PairingCode::query().filter(
        PairingCode::id.eq(pairing.id)
            & PairingCode::used_at.is_null()
            & PairingCode::expires_at.gt(laravel::now())
    ) {
        used_at: Some(laravel::now()),
        status: PairingStatus::Claimed,
        claim_id: Some(claim_id.as_str()),
        poll_secret_hash: Some(ApiToken::hash(&poll_secret)),
        device_name: Some(input.device_name.as_str()),
        platform: input.platform,
        os_version: input.os_version,
        app_version: input.app_version,
        ip: ip,
        expires_at: expires_at,
        updated_at: laravel::now(),
    })
    .await?;
    if claimed != 1 {
        return Err(refused());
    }
    changed(&pairing).await;

    Ok(PairingClaimResource {
        claim_id,
        status: PairingStatus::Claimed,
        poll_secret,
        expires_at,
    })
}

/// What the claiming phone polls. The first answer after approval carries the token.
pub async fn collect(claim_id: &str, poll_secret: &str) -> laravel::Result<PairingClaimStatusResource> {
    let pairing = PairingCode::query()
        .filter(PairingCode::claim_id.eq(claim_id))
        .first()
        .await?
        .filter(|pairing| pairing.poll_secret_hash == Some(ApiToken::hash(poll_secret)))
        .ok_or_else(|| {
            ApiError::response(
                StatusCode::UNAUTHORIZED,
                "invalid_pairing_claim",
                "The pairing claim is unknown or its secret is wrong.",
            )
        })?;
    let status = pairing.current_status();
    if status == PairingStatus::Expired {
        discard_undelivered(&pairing).await?;
    }
    if status != PairingStatus::Approved {
        return Ok(PairingClaimStatusResource { status, device: None });
    }

    // One conditional write, so the token is handed out once.
    let taken = update!(PairingCode::query().filter(
        PairingCode::id.eq(pairing.id)
            & PairingCode::status.eq(PairingStatus::Approved)
            & PairingCode::expires_at.gt(laravel::now())
    ) {
        status: PairingStatus::Consumed,
        updated_at: laravel::now(),
    })
    .await?;
    if taken != 1 {
        return Ok(PairingClaimStatusResource {
            status: PairingStatus::Consumed,
            device: None,
        });
    }
    changed(&pairing).await;

    let record = match pairing.issued_token_id {
        Some(id) => ApiToken::find(id).await?,
        None => None,
    };
    // Revoked, or its owner lost access, between Allow and this poll.
    let (Some(record), Some((user, workspace))) = (record, grantor(&pairing).await?) else {
        discard_undelivered(&pairing).await?;
        return Ok(PairingClaimStatusResource {
            status: PairingStatus::Denied,
            device: None,
        });
    };
    // Made only now, so the plaintext is never stored.
    let token = format!(
        "{}{}",
        record.prefix,
        laravel::str::random(TOKEN_CHARS + 4 - PREFIX_CHARS)
    );
    let expires_at = token_limit(&pairing);
    let scopes = record.granted_scopes();
    update!(ApiToken::query().filter(ApiToken::id.eq(record.id)) {
        token_hash: ApiToken::hash(&token),
        expires_at: Some(expires_at),
        updated_at: laravel::now(),
    })
    .await?;

    Ok(PairingClaimStatusResource {
        status: PairingStatus::Approved,
        device: Some(paired(token, scopes, expires_at, user, workspace)),
    })
}

/// A sign-in of this user's; anyone else's does not exist.
async fn owned(user: &User, id: u64) -> laravel::Result<PairingCode> {
    PairingCode::query()
        .filter(PairingCode::id.eq(id) & PairingCode::user_id.eq(user.id))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn status(user: &User, id: u64) -> laravel::Result<PairingStatusResource> {
    let pairing = owned(user, id).await?;
    if pairing.current_status() == PairingStatus::Expired {
        discard_undelivered(&pairing).await?;
    }

    Ok(PairingStatusResource::from(pairing))
}

fn not_claimed() -> laravel::Error {
    ApiError::response(
        StatusCode::CONFLICT,
        "pairing_not_claimed",
        "No phone is waiting on this code any more.",
    )
}

/// `name`, or `name (2)` and so on when the user already has a token called that.
async fn free_name(user: &User, name: &str) -> laravel::Result<String> {
    let mut candidate = name.to_owned();
    let mut number = 1;
    while ApiToken::query()
        .filter(ApiToken::user_id.eq(user.id) & ApiToken::name.eq(candidate.as_str()))
        .count()
        .await?
        > 0
    {
        number += 1;
        let suffix = format!(" ({number})");
        let kept: String = name.chars().take(NAME_CHARS - suffix.len()).collect();
        candidate = format!("{kept}{suffix}");
    }

    Ok(candidate)
}

/// The owner allows the phone, with no more than the code already offered.
pub async fn approve(
    user: &User,
    id: u64,
    requested: Option<Vec<TokenScope>>,
) -> laravel::Result<PairingStatusResource> {
    let pairing = owned(user, id).await?;
    if pairing.current_status() != PairingStatus::Claimed {
        return Err(not_claimed());
    }
    let (_, workspace) = grantor(&pairing).await?.ok_or_else(not_claimed)?;

    let offered = &pairing.scopes.0;
    let mut scopes = requested.unwrap_or_else(|| offered.clone());
    if scopes.iter().any(|scope| !offered.contains(scope)) {
        let message = "The phone was not offered that scope.";
        return Err(ApiError::fields(message, serde_json::json!({ "scopes": [message] })));
    }
    scopes.push(TokenScope::Read);
    scopes.sort();
    scopes.dedup();

    let name = free_name(user, pairing.device_name.as_deref().unwrap_or("Phone")).await?;
    let window = window();
    // Nothing is given this secret: the real one replaces it when the phone collects.
    let placeholder = format!("oxo_{}", laravel::str::random(TOKEN_CHARS));
    let record = create!(ApiToken {
        user_id: user.id,
        workspace_id: Some(workspace.id),
        name: name.as_str(),
        prefix: &placeholder[..PREFIX_CHARS],
        token_hash: ApiToken::hash(&placeholder),
        scopes: Some(Json(scopes)),
        expires_at: Some(window),
    })
    .await?;
    let approved = update!(PairingCode::query().filter(
        PairingCode::id.eq(pairing.id)
            & PairingCode::status.eq(PairingStatus::Claimed)
            & PairingCode::expires_at.gt(laravel::now())
    ) {
        status: PairingStatus::Approved,
        issued_token_id: Some(record.id),
        expires_at: window,
        updated_at: laravel::now(),
    })
    .await?;
    if approved != 1 {
        record.delete().await?;
        return Err(not_claimed());
    }
    changed(&pairing).await;
    audit(user, "api_token.paired", &record.name).await;

    status(user, id).await
}

pub async fn deny(user: &User, id: u64) -> laravel::Result<PairingStatusResource> {
    let pairing = owned(user, id).await?;
    let denied = update!(PairingCode::query().filter(
        PairingCode::id.eq(pairing.id)
            & PairingCode::status.eq(PairingStatus::Claimed)
            & PairingCode::expires_at.gt(laravel::now())
    ) {
        status: PairingStatus::Denied,
        updated_at: laravel::now(),
    })
    .await?;
    if denied != 1 {
        return Err(not_claimed());
    }
    changed(&pairing).await;
    audit(
        user,
        "api_token.pairing_denied",
        pairing.device_name.as_deref().unwrap_or("Phone"),
    )
    .await;

    status(user, id).await
}
