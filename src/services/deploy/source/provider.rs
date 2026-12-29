//! What a Git provider's own settings and GitHub App offer for cloning.

use std::collections::BTreeMap;

use os::git::GitScheme;

use super::RepositoryAuth;
use super::origin::{Origin, is_ssh, remote};
use crate::models::GitProvider;
use crate::services::git::{self, setting};

/// What the provider's stored settings offer for `repo_url`; `None` leaves the clone anonymous.
/// Credentials are only ever offered to the provider's own addresses, and an internal URL, when
/// set, is the one fetched.
pub fn repository_auth(provider: &GitProvider, repo_url: &str) -> Option<RepositoryAuth> {
    let config = &*provider.config_json;
    if is_ssh(repo_url)
        && let Some(key) = setting(config, "ssh_private_key")
    {
        return Some(RepositoryAuth::SshKey {
            provider_id: provider.id,
            key: key.into(),
        });
    }

    let remote = remote(repo_url)?;
    let path = remote.path.as_str();
    let public = Origin::public(provider)?;
    let internal = Origin::internal(provider);
    let matching: Vec<&Origin> = [Some(&public), internal.as_ref()]
        .into_iter()
        .flatten()
        .filter(|origin| origin.serves(&remote))
        .collect();
    let from = *matching.first()?;
    // Plain HTTP only for a self-hosted server that was configured that way.
    let plain = matches!(provider.provider_type.as_str(), "gitlab" | "gitea")
        && matching.iter().any(|origin| origin.scheme == "http");
    if remote.scheme == GitScheme::Http && !plain {
        return None;
    }
    let url = match &internal {
        Some(internal) => internal.url_for(from, path),
        None if plain && remote.scheme != GitScheme::Https => format!("http://{}/{path}", from.host),
        None => format!("https://{}/{path}", from.host),
    };
    let token = match provider.provider_type.as_str() {
        "github" => format!("x-access-token:{}", setting(config, "access_token")?),
        "bitbucket" => bitbucket_token(config)?,
        _ => format!("oauth2:{}", setting(config, "access_token")?),
    };

    Some(RepositoryAuth::Token {
        url,
        token: token.into(),
    })
}

fn bitbucket_token(config: &BTreeMap<String, String>) -> Option<String> {
    let username = setting(config, "username");
    let email = setting(config, "email");
    if let Some(token) = setting(config, "api_token") {
        let user = match email.or(username) {
            // Atlassian API tokens sign in to the API with an email, which Git does not accept.
            Some(user) if user.contains('@') => "x-bitbucket-api-token-auth",
            Some(user) => user,
            None => "x-token-auth",
        };
        return Some(format!("{user}:{token}"));
    }
    Some(format!(
        "{}:{}",
        git::app_password_username(config)?,
        setting(config, "app_password")?
    ))
}

/// A short-lived installation token for providers connected as a GitHub App.
pub async fn app_auth(provider: &GitProvider, repo_url: &str) -> Result<Option<RepositoryAuth>, String> {
    let config = &*provider.config_json;
    if provider.provider_type != "github"
        || setting(config, "app_id").is_none()
        || setting(config, "private_key").is_none()
    {
        return Ok(None);
    }
    let Some(remote) = remote(repo_url) else {
        return Ok(None);
    };
    let Some(origin) = Origin::public(provider).filter(|origin| origin.serves(&remote)) else {
        return Ok(None);
    };
    let (host, path) = (origin.host, remote.path.as_str());
    let failed = |error: String| format!("GitHub App authentication failed: {error}");

    let api = git::github_api_base(provider.url.as_deref()).map_err(failed)?;
    let jwt = git::github_app_jwt(config).map_err(failed)?;
    let installation = match git::configured_installation(config).map_err(failed)? {
        Some(id) => id,
        None => {
            let repository = path.trim_end_matches('/').trim_end_matches(".git");
            git::github_repository_installation(&api, &jwt, repository)
                .await
                .map_err(failed)?
        }
    };
    let token = git::github_installation_token(&api, &jwt, installation)
        .await
        .map_err(failed)?;

    Ok(Some(RepositoryAuth::Token {
        url: format!("https://{host}/{path}"),
        token: format!("x-access-token:{token}").into(),
    }))
}
