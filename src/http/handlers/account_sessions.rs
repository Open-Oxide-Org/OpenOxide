use laravel::config::session::Driver;
use laravel::db::{self, col};
use laravel::http::{IntoResponse, Response, header};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::actions::account_sessions::{owned_sessions, revoke};
use crate::events::{AuditRecorded, AuditResource};
use crate::models::User;

#[derive(db::FromRow)]
struct SessionRow {
    id: String,
    ip_address: Option<String>,
    user_agent: Option<String>,
    last_activity: Timestamp,
}

#[derive(Serialize)]
struct ActiveSession {
    key: String,
    ip_address: Option<String>,
    browser: &'static str,
    os: &'static str,
    last_activity: Timestamp,
    is_current: bool,
}

pub async fn index(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<Response> {
    let config = &laravel::config().session;
    if config.driver != Driver::Database {
        return Ok(Json(None::<Vec<ActiveSession>>).with_header(header::CACHE_CONTROL, "no-store"));
    }

    let current = request.session()?.id();
    let cutoff = laravel::now()
        .timestamp()
        .checked_sub(*config.lifetime)
        .unwrap_or(Timestamp::MIN);
    let rows: Vec<SessionRow> = owned_sessions(user.id)?
        .select(["id", "ip_address", "user_agent", "last_activity"])
        .filter(col("last_activity").ge(cutoff))
        .order_by(col("last_activity").desc())
        .order_by("id")
        .use_write_connection()
        .get()
        .await?;

    let sessions: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let (browser, os) = describe_device(row.user_agent.as_deref().unwrap_or_default());
            ActiveSession {
                key: session_key(&row.id),
                ip_address: row.ip_address,
                browser,
                os,
                last_activity: row.last_activity,
                is_current: row.id == current,
            }
        })
        .collect();

    Ok(Json(sessions).with_header(header::CACHE_CONTROL, "no-store"))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(key): Params<String>,
    request: Request,
) -> laravel::Result<StatusCode> {
    let current = request.session()?.id();
    let candidates: Vec<String> = owned_sessions(user.id)?
        .filter(col("id").ne(&current))
        .select(["id"])
        .use_write_connection()
        .get()
        .await?;
    let id = candidates
        .into_iter()
        .find(|id| session_key(id) == key)
        .ok_or_else(|| laravel::abort(404))?;

    revoke(user.id, owned_sessions(user.id)?.filter(col("id").eq(id))).await?;
    record(&user, "account.session_revoked").await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn destroy_others(Authenticated(user): Authenticated<User>, request: Request) -> laravel::Result<StatusCode> {
    let current = request.session()?.id();
    revoke(user.id, owned_sessions(user.id)?.filter(col("id").ne(current))).await?;
    record(&user, "account.other_sessions_revoked").await;
    Ok(StatusCode::NO_CONTENT)
}

/// Neither the session ID nor its key is recorded.
async fn record(user: &User, action: &str) {
    AuditRecorded::on(user, action, (AuditResource::User, &user.email)).await;
}

pub(crate) fn session_key(id: &str) -> String {
    format!("{:x}", Sha256::digest(id))
}

fn describe_device(agent: &str) -> (&'static str, &'static str) {
    let browser = [
        (&["Edg/", "EdgA/", "EdgiOS/", "Edge/"][..], "Edge"),
        (&["OPR/", "OPiOS/", "Opera/"][..], "Opera"),
        (&["SamsungBrowser/"][..], "Samsung Internet"),
        (&["Firefox/", "FxiOS/"][..], "Firefox"),
        (&["Chrome/", "CriOS/"][..], "Chrome"),
        (&["Chromium/"][..], "Chromium"),
        (&["Safari/"][..], "Safari"),
    ]
    .into_iter()
    .find(|(tokens, _)| tokens.iter().any(|token| agent.contains(token)))
    .map_or("Unknown browser", |(_, label)| label);

    let os = [
        (&["iPhone", "iPad", "iPod"][..], "iOS"),
        (&["Android"][..], "Android"),
        (&["CrOS"][..], "ChromeOS"),
        (&["Windows"][..], "Windows"),
        (&["Macintosh", "Mac OS X"][..], "macOS"),
        (&["Linux"][..], "Linux"),
    ]
    .into_iter()
    .find(|(tokens, _)| tokens.iter().any(|token| agent.contains(token)))
    .map_or("Unknown OS", |(_, label)| label);

    (browser, os)
}
