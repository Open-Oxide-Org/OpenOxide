use std::time::Duration;

use laravel::config::broadcasting::ConnectionConfig;
use laravel::config::{Config, Env};

/// Room for a whole deployment log chunk or Swarm snapshot; Reverb's own default is 10 kB.
const MAX_REQUEST_SIZE: usize = 1024 * 1024;

/// Publish to Reverb at `REVERB_INTERNAL_URL`, else on loopback, instead of `REVERB_HOST`: that is
/// the public address browsers use, which may not be reachable from the server itself, while Reverb
/// may listen on loopback only. Gives up quickly when Reverb is down.
pub fn use_internal_reverb(config: &mut Config, env: &Env) {
    let url = internal_reverb_url(env, config.reverb.port);
    for connection in config.broadcasting.connections.values_mut() {
        if let ConnectionConfig::Reverb(reverb) = connection {
            reverb.endpoint.clone_from(&url);
            reverb.timeout = Duration::from_secs(1).into();
        }
    }
    config.reverb.max_request_size = config.reverb.max_request_size.max(MAX_REQUEST_SIZE);
}

/// Where this server reaches its own Reverb, which listens on `port`.
pub fn internal_reverb_url(env: &Env, port: u16) -> String {
    env.get::<String>("REVERB_INTERNAL_URL")
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| format!("http://127.0.0.1:{port}"))
}
