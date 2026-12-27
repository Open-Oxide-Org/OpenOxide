use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::fail2ban::{Fail2banChanged, change};
use crate::models::{Server, ServerPolicy, User};
use crate::services::fail2ban::control::Operation;

/// Keeps the panel's own address out of every jail.
pub async fn store(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<Fail2banChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    change(
        user,
        server,
        Operation::WhitelistPanel,
        "server.fail2ban_panel_whitelisted",
    )
    .await
}
