use laravel::auth::Authenticated;
use laravel::cache;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::OsCli;
use serde::Serialize;
use serde_json::json;

use crate::actions::server_leases;
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::packages::RebootServer;
use crate::models::{Server, ServerPolicy, User};
use crate::services::package_control;
use crate::services::server_inspection::{failure, updates_cache_key};

const OWNER: &str = "reboot";
const DELAY_MINUTES: u32 = 1;
/// The minute of notice plus the restart itself, during which nothing else should start.
const LEASE_SECONDS: i64 = 180;

#[derive(Serialize)]
pub struct Boot {
    /// Changes when the host has restarted; absent while it cannot be reached.
    pub boot_id: Option<String>,
}

async fn boot_id(server: &Server) -> Option<String> {
    let executor = package_control::executor(server).await.ok()?;
    let output = OsCli::new(&executor).system().boot_id().run().await.ok()?;
    Some(output.stdout.trim().to_string()).filter(|id| !id.is_empty())
}

pub async fn show(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<Boot>> {
    user.authorize(ServerPolicy::view, &server).await?;

    Ok(Json(Boot {
        boot_id: boot_id(&server).await,
    }))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<RebootServer>,
) -> laravel::Result<(StatusCode, Json<Boot>)> {
    user.authorize(ServerPolicy::administer, &server).await?;
    if form.confirm.trim() != server.name {
        let message = "Type the server's name to confirm.";
        return Err(ApiError::fields(message, json!({ "confirm": [message] })));
    }

    if !server_leases::claim(server.id, OWNER, LEASE_SECONDS).await? {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "server_busy",
            "Another operation is running on this server.",
        ));
    }
    let scheduled = async {
        let executor = package_control::executor(&server).await?;
        let os = OsCli::new(&executor);
        // Read first: it is how the page later tells that the host came back.
        let before = os.system().boot_id().run().await.map_err(|error| failure(&error))?;
        os.system()
            .reboot_in(DELAY_MINUTES)
            .run()
            .await
            .map_err(|error| failure(&error))?;
        Ok::<_, String>(before.stdout.trim().to_string())
    };
    let before = match scheduled.await {
        Ok(before) => before,
        Err(reason) => {
            server_leases::release(server.id, OWNER).await?;
            return Err(ApiError::response(StatusCode::BAD_GATEWAY, "reboot_failed", reason));
        }
    };
    cache::forget(&updates_cache_key(server.id)).await?;
    audit(&user, &server, "server.reboot_requested").await;

    Ok((StatusCode::ACCEPTED, Json(Boot { boot_id: Some(before) })))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<StatusCode> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let cancel = async {
        let executor = package_control::executor(&server).await?;
        OsCli::new(&executor)
            .system()
            .cancel_shutdown()
            .run()
            .await
            .map_err(|error| failure(&error))
    };
    cancel
        .await
        .map_err(|reason| ApiError::response(StatusCode::BAD_GATEWAY, "cancel_failed", reason))?;
    server_leases::release(server.id, OWNER).await?;
    audit(&user, &server, "server.reboot_cancelled").await;

    Ok(StatusCode::NO_CONTENT)
}

async fn audit(user: &User, server: &Server, action: &str) {
    AuditRecorded::emit(user, action, "infrastructure", "server", Some(&server.name), None).await;
}
