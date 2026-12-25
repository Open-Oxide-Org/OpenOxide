use laravel::auth::policy;
use laravel::crypt::Encrypted;
use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::{User, can_use};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailProviderKind {
    Smtp,
    Resend,
}

impl MailProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Smtp => "smtp",
            Self::Resend => "resend",
        }
    }

    /// The transport a notification channel kind names, if it is an email one.
    pub fn of_channel(kind: &str) -> Option<Self> {
        [Self::Smtp, Self::Resend]
            .into_iter()
            .find(|transport| transport.as_str() == kind)
    }
}

#[model]
pub struct MailProvider {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub name: String,
    #[default]
    pub kind: String,
    pub smtp_host: Option<String>,
    #[default]
    pub smtp_port: i32,
    pub username: Option<String>,
    #[serde(skip)]
    pub password_encrypted: Option<Encrypted<String>>,
    #[serde(skip)]
    pub api_key_encrypted: Option<Encrypted<String>>,
    #[default]
    pub encryption: String,
    pub from_address: String,
    pub from_name: Option<String>,
    pub to_addresses: Option<String>,
    #[default]
    pub is_default: bool,
    pub last_test_status: Option<String>,
    pub last_tested_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
}

impl MailProvider {
    pub fn transport(&self) -> MailProviderKind {
        match self.kind.as_str() {
            "resend" => MailProviderKind::Resend,
            _ => MailProviderKind::Smtp,
        }
    }
}

pub struct MailProviderPolicy;

#[policy]
impl MailProviderPolicy {
    pub fn view(user: &User, provider: &MailProvider) -> bool {
        can_use(user, provider.user_id, provider.workspace_id)
    }

    pub fn update(user: &User, provider: &MailProvider) -> bool {
        can_use(user, provider.user_id, provider.workspace_id)
    }

    pub fn delete(user: &User, provider: &MailProvider) -> bool {
        can_use(user, provider.user_id, provider.workspace_id)
    }
}
