use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::wireguard::{NetworkView, PeerView, ServerNetwork};
use crate::models::{Server, ServerPolicy, User, WireguardNetwork, WireguardPeer};

/// This server's place on the private network, for its Network section.
pub async fn show(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<ServerNetwork>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let peer = WireguardPeer::query()
        .filter(WireguardPeer::server_id.eq(Some(server.id)))
        .first()
        .await?;
    let network = match &peer {
        Some(peer) => WireguardNetwork::find(peer.wireguard_network_id).await?,
        None => None,
    };
    let view = network
        .as_ref()
        .zip(peer.as_ref())
        .map(|(network, peer)| PeerView::new(network, peer, Some(&server.name)));

    Ok(Json(ServerNetwork {
        network: network.as_ref().map(NetworkView::from),
        peer: view,
        swarm_address_source: server.swarm_address_source,
        can_administer: ServerPolicy::administer(&user, &server).await?,
    }))
}
