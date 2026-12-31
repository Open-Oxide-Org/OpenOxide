//! Who is subscribed to what, asked of Reverb's signed HTTP API.

use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use laravel::config::broadcasting::ConnectionConfig;
use laravel::http::client;
use serde::Serialize;
use serde_json::Value;
use sha2::Sha256;

#[derive(Serialize)]
pub struct Channel {
    pub name: String,
    pub subscribers: Option<u64>,
}

pub async fn channels() -> Result<Vec<Channel>, String> {
    let config = laravel::config();
    let reverb = config
        .broadcasting
        .connections
        .values()
        .find_map(|connection| match connection {
            ConnectionConfig::Reverb(reverb) if !reverb.app_id.is_empty() => Some(reverb),
            _ => None,
        })
        .ok_or("Reverb is not configured.")?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let path = format!("/apps/{}/channels", reverb.app_id);
    // The signature covers the parameters in name order.
    let query = format!(
        "auth_key={}&auth_timestamp={timestamp}&auth_version=1.0&info=subscription_count",
        reverb.key
    );
    let mut mac = Hmac::<Sha256>::new_from_slice(reverb.secret.as_bytes()).map_err(|error| error.to_string())?;
    mac.update(format!("GET\n{path}\n{query}").as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());

    // Errors quote the signed URL, so none is passed on.
    let unreachable = |_| "Reverb could not be reached.".to_string();
    let response = client::get(format!("{}{path}?{query}&auth_signature={signature}", reverb.endpoint))
        .redact_url()
        .await
        .map_err(unreachable)?;
    let body: Value = response.json().map_err(unreachable)?;
    let mut channels: Vec<Channel> = body["channels"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, details)| Channel {
            name: name.clone(),
            subscribers: details["subscription_count"].as_u64(),
        })
        .collect();
    channels.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(channels)
}
