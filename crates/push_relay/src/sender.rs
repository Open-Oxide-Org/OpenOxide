use std::time::Duration;

use crate::message::Message;

/// None of these may carry the device token or the message text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    NotConfigured,
    /// The provider says the device is gone; the panel should forget the token.
    InvalidToken,
    Failed(String),
}

#[async_trait::async_trait]
pub trait Sender: Send + Sync {
    async fn send(&self, message: &Message) -> Result<(), SendError>;
}

// Post-quantum key exchange would pull in a C crypto library, as `crates/dns` also avoids...
#[allow(deprecated)]
pub(crate) fn http_client() -> reqwest::Client {
    // Fails only when a provider is already installed, which serves just as well.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("static client settings")
}

/// APNs carries the device token in the URL, so the URL is dropped from errors.
pub(crate) fn transport(error: reqwest::Error) -> SendError {
    SendError::Failed(error.without_url().to_string())
}
