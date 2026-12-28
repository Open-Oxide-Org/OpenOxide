use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::model::update;
use laravel::prelude::*;
use laravel::task;
use serde::Serialize;

use crate::actions::server_leases;
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::wireguard::StoreSwarmAddress;
use crate::models::{Server, ServerPolicy, SwarmAddressSource, User};
use crate::services::swarm::{self, address};

#[derive(Serialize)]
pub struct SwarmAddressChanged {
    pub source: SwarmAddressSource,
    /// Whether a running one-node cluster was recreated on the new address.
    pub cluster_moved: bool,
}

fn refuse(code: &'static str, message: impl Into<String>) -> laravel::Error {
    ApiError::response(StatusCode::CONFLICT, code, message)
}

/// Chooses the address this server's Swarm uses. A server outside a cluster only records it for
/// the next `init`; a one-node cluster is moved, once confirmed.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    mut server: Server,
    Valid(form): Valid<StoreSwarmAddress>,
) -> laravel::Result<Json<SwarmAddressChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let mesh = match form.source {
        SwarmAddressSource::Mesh => Some(
            address::mesh_address(&server)
                .await
                .map_err(|reason| refuse("not_on_network", reason))?,
        ),
        SwarmAddressSource::Public => None,
    };

    let in_cluster = server.swarm_state.as_deref() == Some("active");
    let cluster_moved = in_cluster && form.source != server.swarm_address_source;
    if cluster_moved {
        let advertise = mesh
            .or_else(|| swarm::advertise_addr(&server.host, server.public_ip.as_deref()))
            .ok_or_else(|| refuse("no_public_address", "This server has no public address on record."))?;
        if !form.confirm {
            return Err(refuse(
                "confirmation_required",
                "Moving the cluster recreates it on the new address. Confirm to continue.",
            ));
        }
        // Spawned so leaving the page does not abandon the cluster halfway.
        let target = server.clone();
        task::spawn(async move { move_cluster(&target, &advertise).await }).await??;
    }

    update!(server {
        swarm_address_source: form.source
    })
    .await?;
    if cluster_moved && let Err(error) = swarm::sync(&mut server).await {
        tracing::warn!(server = server.id, %error, "The moved cluster was not read back");
    }

    let detail = match form.source {
        SwarmAddressSource::Public => "public",
        SwarmAddressSource::Mesh => "private network",
    };
    AuditRecorded::emit(
        &user,
        "server.swarm_address_changed",
        "infrastructure",
        "server",
        Some(&server.name),
        Some(detail),
    )
    .await;

    Ok(Json(SwarmAddressChanged {
        source: form.source,
        cluster_moved,
    }))
}

async fn move_cluster(server: &Server, advertise: &str) -> laravel::Result<()> {
    let failed = |reason: String| ApiError::response(StatusCode::BAD_GATEWAY, "swarm_failed", reason);
    let moving = async {
        let docker = swarm::docker(server).map_err(failed)?;
        let status = swarm::status(&docker).await.map_err(failed)?;
        if !status.manager {
            return Err(refuse("not_manager", "Only a manager can move its cluster."));
        }
        if status.nodes != 1 {
            return Err(refuse(
                "multi_node",
                "Only a one-node cluster can be moved. Other nodes would have to leave and join again.",
            ));
        }
        docker
            .swarm()
            .init()
            .force_new_cluster()
            .advertise_addr(advertise)
            .run()
            .await
            .map(drop)
            .map_err(|error| failed(error.to_string()))
    };
    server_leases::holding(server.id, 300, moving)
        .await?
        .unwrap_or_else(|| {
            Err(refuse(
                "server_busy",
                "Another operation is running on this server. Try again when it finishes.",
            ))
        })
}
