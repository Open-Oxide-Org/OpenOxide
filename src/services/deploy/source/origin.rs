//! The addresses a Git provider answers on, and which of them a repository URL points at.

use os::git::{GitRemote, GitScheme};

use crate::models::GitProvider;
use crate::services::git;

/// An HTTPS, `ssh://` or `git@host:path` remote.
pub(super) fn remote(url: &str) -> Option<GitRemote> {
    url.parse().ok()
}

/// One address of a provider; `prefix` is the path it is installed under.
pub(super) struct Origin {
    pub(super) scheme: String,
    /// With the port, when it is not the scheme's own.
    pub(super) host: String,
    hostname: String,
    prefix: String,
}

impl Origin {
    fn parse(kind: &str, url: Option<&str>) -> Option<Self> {
        let address = remote(&git::base_url(kind, url)?)?;
        let prefix = address.path.trim_end_matches('/');
        Some(Self {
            scheme: address.scheme.to_string(),
            host: address.authority(),
            prefix: if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}/")
            },
            hostname: address.host,
        })
    }

    /// Whether `remote` is on this server. SSH listens on a port of its own, so only web remotes
    /// have to agree on it.
    pub(super) fn serves(&self, remote: &GitRemote) -> bool {
        match remote.scheme {
            GitScheme::Http | GitScheme::Https => self.host == remote.authority(),
            GitScheme::Ssh | GitScheme::Git => self.hostname == remote.host,
        }
    }

    pub(super) fn public(provider: &GitProvider) -> Option<Self> {
        Self::parse(&provider.provider_type, provider.url.as_deref())
    }

    pub(super) fn internal(provider: &GitProvider) -> Option<Self> {
        let url = git::internal_url(&provider.provider_type, &provider.config_json)?;
        Self::parse(&provider.provider_type, Some(url))
    }

    /// The repository at `path` on `from`, as this address spells it.
    pub(super) fn url_for(&self, from: &Self, path: &str) -> String {
        let repository = path.strip_prefix(&from.prefix).unwrap_or(path);
        format!("{}://{}/{}{repository}", self.scheme, self.host, self.prefix)
    }
}

/// `repo_url` as the provider's other address (public or internal) spells it.
pub fn repository_aliases(provider: &GitProvider, repo_url: &str) -> Vec<String> {
    let (Some(remote), Some(public), Some(internal)) =
        (remote(repo_url), Origin::public(provider), Origin::internal(provider))
    else {
        return Vec::new();
    };

    [(&public, &internal), (&internal, &public)]
        .into_iter()
        .filter(|(from, _)| from.serves(&remote))
        .map(|(from, to)| to.url_for(from, &remote.path))
        .collect()
}

pub(super) fn is_ssh(repo_url: &str) -> bool {
    !remote(repo_url).is_some_and(|remote| matches!(remote.scheme, GitScheme::Http | GitScheme::Https))
}
