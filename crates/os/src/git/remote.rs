//! Reading Git remotes: URLs and the `user@host:path` shorthand.

use std::str::FromStr;

use strum::{Display, EnumString};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumString)]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum GitScheme {
    Http,
    Https,
    Ssh,
    Git,
}

impl GitScheme {
    pub fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
            Self::Ssh => 22,
            Self::Git => 9418,
        }
    }
}

/// Where a repository lives. Any user name or password in the address is dropped, so a remote is
/// safe to print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRemote {
    /// The shorthand is [`GitScheme::Ssh`].
    pub scheme: GitScheme,
    /// Lowercase, without the port.
    pub host: String,
    /// `None` for the scheme's own port.
    pub port: Option<u16>,
    /// Without its leading `/`.
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a Git remote address")]
pub struct GitRemoteError;

impl GitRemote {
    /// `host`, with the port when it is not the scheme's own.
    pub fn authority(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }
}

impl FromStr for GitRemote {
    type Err = GitRemoteError;

    fn from_str(remote: &str) -> Result<Self, Self::Err> {
        let (scheme, authority, path) = match remote.split_once("://") {
            Some((scheme, rest)) => {
                let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
                (scheme.parse().map_err(|_| GitRemoteError)?, authority, path)
            }
            None => {
                let (authority, path) = remote.split_once(':').ok_or(GitRemoteError)?;
                if authority.contains('/') {
                    return Err(GitRemoteError);
                }
                (GitScheme::Ssh, authority, path)
            }
        };
        let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
        // A colon inside `[..]` belongs to an IPv6 address.
        let (host, port) = match host.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => (host, Some(port.parse::<u16>().map_err(|_| GitRemoteError)?)),
            _ => (host, None),
        };
        if host.is_empty() {
            return Err(GitRemoteError);
        }

        Ok(Self {
            scheme,
            host: host.to_ascii_lowercase(),
            port: port.filter(|port| *port != scheme.default_port()),
            path: path.trim_start_matches('/').to_owned(),
        })
    }
}
