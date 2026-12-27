//! A server's Fail2Ban, for whoever manages the server.

use std::net::IpAddr;

use laravel::auth::Authenticated;
use laravel::http::middleware::{Throttle, Timeout};
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use serde::Serialize;

use super::{fail2ban_bans, fail2ban_jails, fail2ban_whitelists};
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::fail2ban::{UpdateFail2ban, refusal_code};
use crate::http::dto::snapshot::Reread;
use crate::http::middleware::client_ip;
use crate::models::{Server, ServerPolicy, User};
use crate::services::fail2ban::control::{self, Operation};
use crate::services::fail2ban::guard;
use crate::services::fail2ban::inspect::{self, HostReport, Jail, ServiceState};
use crate::services::server::snapshot::{self, Kind, Snapshot};

/// Every Fail2Ban route, registered inside the signed-in web group.
pub fn routes(route: &mut Router) {
    // The same bucket as the firewall's changes.
    let limit = || Throttle::per_minute(20).bucket("server-control");
    let slow = || Timeout::after(2.minutes());

    route.get("/servers/{server}/fail2ban", show).middleware(slow());
    route
        .put("/servers/{server}/fail2ban", update)
        .middleware(limit())
        .middleware(slow());
    route.get("/servers/{server}/fail2ban/jails/{jail}", fail2ban_jails::show);
    route
        .post("/servers/{server}/fail2ban/jails/{jail}/bans", fail2ban_bans::store)
        .middleware(limit())
        .middleware(slow());
    route
        .delete(
            "/servers/{server}/fail2ban/jails/{jail}/bans/{ip}",
            fail2ban_bans::destroy,
        )
        .middleware(limit())
        .middleware(slow());
    route
        .post("/servers/{server}/fail2ban/whitelist", fail2ban_whitelists::store)
        .middleware(limit())
        .middleware(slow());
}

#[derive(Serialize)]
pub struct JailView {
    #[serde(flatten)]
    jail: Jail,
    /// Whether every address the panel knows for itself is ignored here.
    panel_whitelisted: bool,
}

#[derive(Serialize)]
pub struct Fail2banView {
    service: ServiceState,
    version: Option<String>,
    installable: bool,
    jails: Vec<JailView>,
    /// Empty when the panel cannot tell its own address.
    panel_ips: Vec<IpAddr>,
    your_ip: Option<IpAddr>,
}

#[derive(Serialize)]
pub struct Fail2banChanged {
    pub message: String,
}

fn view(report: HostReport, panel_ips: Vec<IpAddr>, your_ip: Option<IpAddr>) -> Fail2banView {
    let jails = report
        .jails
        .into_iter()
        .map(|jail| JailView {
            panel_whitelisted: !panel_ips.is_empty() && panel_ips.iter().all(|ip| guard::covers(&jail.ignored, *ip)),
            jail,
        })
        .collect();
    Fail2banView {
        service: report.service,
        version: report.version,
        installable: report.installable,
        jails,
        panel_ips,
        your_ip,
    }
}

pub(super) fn your_ip() -> Option<IpAddr> {
    client_ip().as_deref().and_then(guard::parse_ip)
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(reread): Query<Reread>,
) -> laravel::Result<Json<Snapshot<Fail2banView>>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let inspected = snapshot::read(server.id, Kind::Fail2ban, reread.forced(), move || {
        let server = server.clone();
        async move { inspect::look(&server).await }
    })
    .await?;

    let your_ip = your_ip();
    Ok(Json(inspected.map(|look| view(look.host, look.panel_ips, your_ip))))
}

/// Starts or stops the service.
pub async fn update(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<UpdateFail2ban>,
) -> laravel::Result<Json<Fail2banChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let action = if form.running {
        "server.fail2ban_started"
    } else {
        "server.fail2ban_stopped"
    };
    change(user, server, Operation::SetRunning(form.running), action).await
}

/// Runs one change and records it, whether or not the host carried it out.
pub(super) async fn change(
    user: User,
    server: Server,
    operation: Operation,
    action: &str,
) -> laravel::Result<Json<Fail2banChanged>> {
    // Spawned so leaving the page does not abandon a change half made.
    let target = server.clone();
    let applying = task::spawn(async move { control::apply(&target, operation).await });
    let applied = applying.await??.map_err(|refused| {
        let (status, code) = refusal_code(&refused);
        ApiError::response(status, code, refused.to_string())
    })?;

    let detail = match &applied.error {
        Some(error) => format!("{} (failed: {error})", applied.detail),
        None => applied.detail.clone(),
    };
    let detail: String = detail.chars().take(500).collect();
    AuditRecorded::emit(
        &user,
        action,
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&detail),
    )
    .await;

    match applied.error {
        Some(error) => Err(ApiError::response(StatusCode::BAD_GATEWAY, "fail2ban_failed", error)),
        None => Ok(Json(Fail2banChanged {
            message: applied.message,
        })),
    }
}
