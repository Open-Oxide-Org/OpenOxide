use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::actions::wireguard;
use crate::http::dto::wireguard::{NetworkView, PeerView, StoreNetwork, UpdateNetwork};
use crate::models::{Server, User, WireguardNetwork, WireguardPeer, Workspace};

#[derive(serde::Serialize)]
struct ServerOption {
    id: u64,
    name: String,
}

/// The network with this id, for whoever may see it.
pub(crate) async fn network(id: u64) -> laravel::Result<WireguardNetwork> {
    WireguardNetwork::query().find_or_fail(id).await
}

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let network = WireguardNetwork::query()
        .filter(crate::in_workspace!(WireguardNetwork, scope))
        .first()
        .await?;
    let servers = Server::query()
        .filter(crate::workspace_servers!(scope))
        .order_by(Server::name.asc())
        .get()
        .await?;

    let peers = match &network {
        Some(network) => {
            WireguardPeer::query()
                .filter(WireguardPeer::wireguard_network_id.eq(network.id))
                .order_by(WireguardPeer::id.asc())
                .get()
                .await?
        }
        None => Vec::new(),
    };
    let ids: Vec<u64> = peers.iter().filter_map(|peer| peer.server_id).collect();
    let taken = WireguardPeer::query()
        .filter(WireguardPeer::server_id.is_in(servers.iter().map(|server| Some(server.id)).collect::<Vec<_>>()))
        .get()
        .await?;
    let available: Vec<ServerOption> = servers
        .iter()
        .filter(|server| !taken.iter().any(|peer| peer.server_id == Some(server.id)))
        .map(|server| ServerOption {
            id: server.id,
            name: server.name.clone(),
        })
        .collect();
    let members = Server::query().filter(Server::id.is_in(ids)).get().await?;
    let views: Vec<PeerView> = match &network {
        Some(network) => peers
            .iter()
            .map(|peer| {
                let name = members
                    .iter()
                    .find(|server| Some(server.id) == peer.server_id)
                    .map(|server| server.name.as_str());
                PeerView::new(network, peer, name)
            })
            .collect(),
        None => Vec::new(),
    };

    Ok(inertia::render(
        "Networks",
        props! {
            network => network.as_ref().map(NetworkView::from),
            peers => views,
            availableServers => available,
            canManage => workspace.role.can_manage(),
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreNetwork>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::active(&user).await?;
    wireguard::create_network(&user, &workspace, &form).await?;

    Ok(redirect!(index).with("status", "Private network created."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Path(id): Path<u64>,
    Valid(form): Valid<UpdateNetwork>,
) -> laravel::Result<Redirect> {
    wireguard::update_network(&user, network(id).await?, &form).await?;

    Ok(redirect!(index).with("status", "Private network updated."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Path(id): Path<u64>) -> laravel::Result<Redirect> {
    wireguard::delete_network(&user, network(id).await?).await?;

    Ok(redirect!(index).with("status", "Private network deleted."))
}
