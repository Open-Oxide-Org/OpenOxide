use serde::Serialize;

use crate::services::notifications::NotificationChannelConfig;

use crate::models::{MailProvider, NotificationChannel};

/// What the channel form shows of a mail provider; never its credentials.
#[derive(Serialize)]
pub struct MailProviderChoice {
    pub id: u64,
    pub name: String,
    pub kind: &'static str,
    pub from_address: String,
}

impl From<&MailProvider> for MailProviderChoice {
    fn from(provider: &MailProvider) -> Self {
        Self {
            id: provider.id,
            name: provider.name.clone(),
            kind: provider.transport().as_str(),
            from_address: provider.from_address.clone(),
        }
    }
}

/// A channel with the settings its edit form shows. Secrets stay on the server.
#[derive(Serialize)]
pub struct NotificationChannelView {
    #[serde(flatten)]
    pub channel: NotificationChannel,
    pub config: NotificationChannelConfig,
    /// Which secrets are saved, so the form can offer "leave blank to keep".
    pub secrets_set: Vec<&'static str>,
}

impl NotificationChannelView {
    /// A linked channel reads its type and summary from the provider, so edits there show here.
    pub fn new(mut channel: NotificationChannel, providers: &[MailProvider]) -> Self {
        let linked = providers
            .iter()
            .find(|provider| Some(provider.id) == channel.mail_provider_id);
        if let Some(provider) = linked {
            channel.kind = provider.transport().as_str().to_string();
            let to = channel.config_encrypted.to_addresses.as_deref().unwrap_or_default();
            channel.summary = format!("{} · {to}", provider.name);
        }
        let config = channel.config_encrypted.redacted();
        let secrets_set = channel.config_encrypted.secrets_set();
        Self {
            channel,
            config,
            secrets_set,
        }
    }
}

#[laravel::input]
pub struct StoreNotificationChannel {
    #[validate(required, max_length(120))]
    pub name: String,
    #[validate(required)]
    pub kind: String,
    #[serde(default)]
    pub is_default: bool,
    pub config: NotificationChannelConfig,
    pub mail_provider_id: Option<u64>,
}

#[laravel::input]
pub struct UpdateNotificationChannel {
    #[validate(required, max_length(120))]
    pub name: String,
    #[validate(required)]
    pub kind: String,
    #[serde(default)]
    pub is_default: bool,
    pub config: NotificationChannelConfig,
    pub mail_provider_id: Option<u64>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct TestNotificationChannelInput {
    #[validate(required)]
    pub kind: String,
    /// A saved channel whose secrets fill the ones left blank.
    pub channel_id: Option<u64>,
    pub config: NotificationChannelConfig,
    pub mail_provider_id: Option<u64>,
}

unique_name_per_user!(
    StoreNotificationChannel,
    NotificationChannel,
    "notification_channel",
    "A notification channel with this name already exists."
);

unique_name_per_user!(
    UpdateNotificationChannel,
    NotificationChannel,
    "notification_channel",
    "A notification channel with this name already exists."
);
