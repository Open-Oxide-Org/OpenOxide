//! Credentials for cloning a service's repository, from its Git provider.

mod origin;
mod provider;

use std::fmt;

use base64::Engine as _;
use secrecy::{ExposeSecret, SecretString};

use self::origin::is_ssh;
pub use self::origin::repository_aliases;
pub use self::provider::{app_auth, repository_auth};
use super::plan::{ComposeSource, DeployPlan};
use crate::models::{GitProvider, Project, Service, SshKey};
use crate::services::git;

pub enum RepositoryAuth {
    /// `token` is `user:secret`, sent as HTTP Basic to `url`.
    Token {
        url: String,
        token: SecretString,
    },
    SshKey {
        provider_id: u64,
        key: SecretString,
    },
    /// The key chosen on the service itself, for a Git URL with no provider.
    ServiceKey {
        key_id: u64,
        key: SecretString,
    },
}

// `SecretString` is not comparable on its own.
impl PartialEq for RepositoryAuth {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Token { url, token }, Self::Token { url: u, token: t }) => {
                url == u && token.expose_secret() == t.expose_secret()
            }
            (Self::SshKey { provider_id: id, key }, Self::SshKey { provider_id: i, key: k })
            | (Self::ServiceKey { key_id: id, key }, Self::ServiceKey { key_id: i, key: k }) => {
                id == i && key.expose_secret() == k.expose_secret()
            }
            _ => false,
        }
    }
}

impl Eq for RepositoryAuth {}

// Written by hand so that a token or private key can never be printed.
impl fmt::Debug for RepositoryAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Token { .. } => f.write_str("Token([REDACTED])"),
            Self::SshKey { provider_id, .. } => write!(f, "SshKey(provider {provider_id}, [REDACTED])"),
            Self::ServiceKey { key_id, .. } => write!(f, "ServiceKey(key {key_id}, [REDACTED])"),
        }
    }
}

impl RepositoryAuth {
    /// Everything of this that must never reach a deployment log.
    pub fn secrets(&self) -> Vec<String> {
        let Self::Token { token, .. } = self else {
            return Vec::new();
        };
        let token = token.expose_secret();
        let secret = token.split_once(':').map_or(token, |(_, secret)| secret);
        vec![
            secret.to_string(),
            base64::engine::general_purpose::STANDARD.encode(token),
        ]
    }
}

/// The private half of `user_id`'s saved key; `owner` names whose key it is in errors.
async fn private_key(key_id: u64, user_id: u64, owner: &str) -> Result<SecretString, String> {
    let key = SshKey::query()
        .filter(SshKey::id.eq(key_id) & SshKey::user_id.eq(user_id) & SshKey::is_local.is_null())
        .first()
        .await
        .map_err(|error| format!("Could not load the {owner}'s SSH key: {error}"))?
        .ok_or_else(|| format!("The {owner}'s SSH key is not available."))?;

    Ok((*key.private_key_encrypted).clone().into())
}

/// The provider's linked SSH key comes first, then its stored settings, then its GitHub App.
pub async fn clone_auth(provider: &GitProvider, repo_url: &str) -> Result<Option<RepositoryAuth>, String> {
    if is_ssh(repo_url)
        && let Some(key_id) = provider.ssh_key_id
    {
        return Ok(Some(RepositoryAuth::SshKey {
            provider_id: provider.id,
            key: private_key(key_id, provider.user_id, "Git provider").await?,
        }));
    }

    match repository_auth(provider, repo_url) {
        Some(auth) => Ok(Some(auth)),
        None => app_auth(provider, repo_url).await,
    }
}

pub(crate) async fn resolve_auth(service: &Service, plan: &DeployPlan) -> Result<Option<RepositoryAuth>, String> {
    let repo_url = match plan {
        DeployPlan::App { drop: Some(_), .. } => return Ok(None),
        DeployPlan::App { repo_url, .. } => repo_url,
        DeployPlan::Compose(compose) => match &compose.source {
            ComposeSource::Git { repo_url, .. } => repo_url,
            ComposeSource::Raw { .. } => return Ok(None),
        },
        DeployPlan::Image { .. } | DeployPlan::Database { .. } | DeployPlan::Release { .. } => return Ok(None),
    };
    if is_ssh(repo_url)
        && let Some(key_id) = service.ssh_key_id
    {
        let project = Project::find_or_fail(service.project_id)
            .await
            .map_err(|error| format!("Could not load the project: {error}"))?;
        return Ok(Some(RepositoryAuth::ServiceKey {
            key_id,
            key: private_key(key_id, project.user_id, "service").await?,
        }));
    }
    let Some(provider_id) = service.git_provider_id else {
        return Ok(None);
    };
    let load = async {
        let project = Project::find_or_fail(service.project_id).await?;
        GitProvider::query()
            .filter(GitProvider::id.eq(provider_id) & GitProvider::user_id.eq(project.user_id))
            .first()
            .await
    };
    let Some(mut provider) = load
        .await
        .map_err(|error| format!("Could not load the Git provider: {error}"))?
    else {
        return Err("The service's Git provider no longer exists.".to_string());
    };

    git::oauth::ensure_fresh(&mut provider).await?;

    clone_auth(&provider, repo_url).await
}
