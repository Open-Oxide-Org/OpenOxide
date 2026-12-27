use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde_json::json;

use super::fail2ban::{Fail2banChanged, change, your_ip};
use super::fail2ban_jails::jail_name;
use crate::http::dto::errors::ApiError;
use crate::http::dto::fail2ban::StoreFail2banBan;
use crate::models::{Server, ServerPolicy, User};
use crate::services::fail2ban::control::{Operation, parse_target};
use crate::services::fail2ban::guard;

fn invalid_ip(message: &str) -> laravel::Error {
    ApiError::fields(message, json!({ "ip": [message] }))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, jail)): Path<(u64, String)>,
    Valid(form): Valid<StoreFail2banBan>,
) -> laravel::Result<Json<Fail2banChanged>> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::administer, &server).await?;

    let jail = jail_name(&jail)?;
    let ip = guard::parse_ip(&form.ip).ok_or_else(|| invalid_ip("Enter one IPv4 or IPv6 address, without a mask."))?;
    let operation = Operation::Ban {
        jail,
        ip,
        admin: your_ip(),
        acknowledged: form.acknowledged,
    };
    change(user, server, operation, "server.fail2ban_ip_banned").await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, jail, ip)): Path<(u64, String, String)>,
) -> laravel::Result<Json<Fail2banChanged>> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::administer, &server).await?;

    let jail = jail_name(&jail)?;
    let target = parse_target(&ip).ok_or_else(|| invalid_ip("That is not an address."))?;
    change(
        user,
        server,
        Operation::Unban { jail, target },
        "server.fail2ban_ip_unbanned",
    )
    .await
}
