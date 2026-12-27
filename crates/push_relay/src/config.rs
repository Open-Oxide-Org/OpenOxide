//! Settings from the environment. A platform with missing or broken credentials is left off with a
//! warning rather than stopping the relay.

use std::sync::Arc;
use std::time::Duration;

use crate::apns::{APNS_SANDBOX_URL, APNS_URL, Apns, ApnsCredentials};
use crate::fcm::{FCM_URL, Fcm};
use crate::limit::RateLimiter;
use crate::sender::Sender;
use crate::server::Relay;

const DEFAULT_LISTEN: &str = "0.0.0.0:8787";
const DEFAULT_MESSAGES_PER_MINUTE: u32 = 600;

pub fn listen_address() -> String {
    var("PUSH_RELAY_LISTEN").unwrap_or_else(|| DEFAULT_LISTEN.to_string())
}

pub fn relay_from_env() -> Relay {
    let limit = var("PUSH_RELAY_RATE_LIMIT")
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_MESSAGES_PER_MINUTE);

    Relay {
        fcm: configured("FCM", fcm()),
        apns: configured("APNs", apns()),
        auth_token: var("PUSH_RELAY_AUTH_TOKEN"),
        limiter: RateLimiter::new(limit, Duration::from_secs(60)),
        trust_proxy: flag("PUSH_RELAY_TRUST_PROXY"),
    }
}

fn fcm() -> Result<Option<Fcm>, String> {
    let Some(account) = var("FCM_SERVICE_ACCOUNT_JSON") else {
        return Ok(None);
    };
    // The JSON itself, or the path of the file holding it.
    let account = if account.trim_start().starts_with('{') {
        account
    } else {
        std::fs::read_to_string(&account).map_err(|_| "FCM_SERVICE_ACCOUNT_JSON names an unreadable file")?
    };

    Fcm::new(&account, var("FCM_PROJECT_ID").as_deref(), FCM_URL).map(Some)
}

fn apns() -> Result<Option<Apns>, String> {
    let values = [
        var("APNS_KEY_ID"),
        var("APNS_TEAM_ID"),
        var("APNS_BUNDLE_ID"),
        var("APNS_PRIVATE_KEY_PEM"),
    ];
    if values.iter().all(Option::is_none) {
        return Ok(None);
    }
    let [Some(key_id), Some(team_id), Some(bundle_id), Some(pem)] = values else {
        return Err("set all of APNS_KEY_ID, APNS_TEAM_ID, APNS_BUNDLE_ID and APNS_PRIVATE_KEY_PEM".to_string());
    };
    let credentials = ApnsCredentials {
        key_id: &key_id,
        team_id: &team_id,
        bundle_id: &bundle_id,
        // Env files often hold the PEM on one line with literal `\n`.
        private_key_pem: &pem.replace("\\n", "\n"),
    };
    let url = if flag("APNS_SANDBOX") {
        APNS_SANDBOX_URL
    } else {
        APNS_URL
    };

    Apns::new(credentials, url).map(Some)
}

fn configured<S: Sender + 'static>(name: &str, sender: Result<Option<S>, String>) -> Option<Arc<dyn Sender>> {
    match sender {
        Ok(Some(sender)) => Some(Arc::new(sender)),
        Ok(None) => None,
        Err(reason) => {
            eprintln!("warning: {name} is off: {reason}");
            None
        }
    }
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn flag(name: &str) -> bool {
    var(name).is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes"))
}
