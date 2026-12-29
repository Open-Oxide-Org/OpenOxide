//! The panel's Ed25519 key, and where hosts are told to find it.

use std::path::Path;

use agent_proto::identity::load_or_create;
use agent_proto::transport::{PanelListener, RelayChoice};
use agent_proto::{EndpointId, SecretKey};
use laravel::cache;
use laravel::time::ToSpan;

use super::releases;
use crate::config::agent::Agent;
use crate::models::Server;

pub const KEY_FILE: &str = "panel.key";
const RELAY_KEY: &str = "agent:panel_relay";

/// Losing this file means pairing every host again.
pub fn key() -> Result<SecretKey, String> {
    let dir = laravel::config().section::<Agent>().identity_dir.clone();
    load_or_create(&Path::new(&dir).join(KEY_FILE)).map_err(|error| error.to_string())
}

pub fn endpoint_id() -> Result<EndpointId, String> {
    Ok(key()?.public())
}

/// Records the relay the listening process settled on, for processes that install hosts.
pub async fn remember_relay(listener: &PanelListener) -> laravel::Result<()> {
    let address = listener.endpoint().addr();
    if let Some(url) = address.relay_urls().next() {
        let url = url.to_string();
        let known: Option<String> = cache::get(RELAY_KEY).await?;
        if known.as_ref() != Some(&url) {
            tracing::info!(relay = %url, "Panel home relay selected");
        }
        cache::put(RELAY_KEY, url, 7.days()).await?;
    }
    Ok(())
}

async fn relay_url(choice: &RelayChoice) -> Option<String> {
    match choice {
        RelayChoice::Disabled => None,
        RelayChoice::Custom(url) => Some(url.to_string()),
        RelayChoice::Default => cache::get(RELAY_KEY).await.ok().flatten(),
    }
}

/// What a host needs to find and recognise this panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelEnv {
    pub id: String,
    /// Comma separated `host:port`.
    pub addrs: String,
    pub relay_url: Option<String>,
    /// The `OPENOXIDE_IROH_RELAY` the host uses itself.
    pub relay: String,
}

/// `None` when the panel does not listen for hosts.
pub async fn panel_env(server: &Server) -> Result<Option<PanelEnv>, String> {
    let Some(address) = releases::panel_address_for(server) else {
        return Ok(None);
    };
    let relay = laravel::config().section::<Agent>().iroh_relay.trim().to_string();
    let choice = RelayChoice::parse(&relay).map_err(|error| error.to_string())?;
    Ok(Some(PanelEnv {
        id: endpoint_id()?.to_string(),
        addrs: address,
        relay_url: relay_url(&choice).await,
        relay: if relay.is_empty() { "default".into() } else { relay },
    }))
}
