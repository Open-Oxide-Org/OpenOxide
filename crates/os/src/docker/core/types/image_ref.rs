//! Reading image references.

use std::fmt;
use std::str::FromStr;

/// The longest repository name a registry accepts, its domain included.
const MAX_NAME: usize = 255;
const MAX_TAG: usize = 128;

/// `[registry/]repository[:tag][@digest]`, spelled as it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub registry: Option<String>,
    pub repository: String,
    pub tag: Option<String>,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImageRefError {
    #[error("the image reference is empty")]
    Empty,
    #[error("the registry host is invalid")]
    Registry,
    #[error("the repository name is invalid")]
    Repository,
    #[error("the tag is invalid")]
    Tag,
    #[error("the digest is invalid")]
    Digest,
}

impl FromStr for ImageRef {
    type Err = ImageRefError;

    fn from_str(image: &str) -> Result<Self, Self::Err> {
        if image.is_empty() {
            return Err(ImageRefError::Empty);
        }
        let (name, digest) = match image.split_once('@') {
            Some((name, digest)) if valid_digest(digest) => (name, Some(digest)),
            Some(_) => return Err(ImageRefError::Digest),
            None => (image, None),
        };
        let repository = repository_of(name);
        let tag = name[repository.len()..].strip_prefix(':');
        if tag.is_some_and(|tag| !valid_tag(tag)) {
            return Err(ImageRefError::Tag);
        }
        if repository.len() > MAX_NAME {
            return Err(ImageRefError::Repository);
        }
        // The first part names a registry only when it could not be a repository on Docker Hub.
        let (registry, path) = match repository.split_once('/') {
            Some((first, rest)) if first.contains(['.', ':']) || first == "localhost" => (Some(first), rest),
            _ => (None, repository),
        };
        if registry.is_some_and(|registry| !valid_registry(registry)) {
            return Err(ImageRefError::Registry);
        }
        if !path.split('/').all(valid_component) {
            return Err(ImageRefError::Repository);
        }

        Ok(Self {
            registry: registry.map(str::to_owned),
            repository: path.to_owned(),
            tag: tag.map(str::to_owned),
            digest: digest.map(str::to_owned),
        })
    }
}

impl fmt::Display for ImageRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(registry) = &self.registry {
            write!(f, "{registry}/")?;
        }
        f.write_str(&self.repository)?;
        if let Some(tag) = &self.tag {
            write!(f, ":{tag}")?;
        }
        if let Some(digest) = &self.digest {
            write!(f, "@{digest}")?;
        }
        Ok(())
    }
}

/// Lowercase letters and digits, joined by `.`, `_`, `__` or any run of `-`.
fn valid_component(component: &str) -> bool {
    let alphanumeric = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    component.starts_with(alphanumeric)
        && component.ends_with(alphanumeric)
        && component
            .split(alphanumeric)
            .all(|separator| matches!(separator, "" | "." | "_" | "__") || separator.bytes().all(|b| b == b'-'))
}

fn valid_registry(registry: &str) -> bool {
    !registry.starts_with(['-', '.'])
        && registry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

fn valid_tag(tag: &str) -> bool {
    tag.len() <= MAX_TAG
        && tag.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn valid_digest(digest: &str) -> bool {
    digest.split_once(':').is_some_and(|(algorithm, hex)| {
        !algorithm.is_empty()
            && algorithm
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+._-".contains(c))
            && hex.len() >= 32
            && hex.chars().all(|c| c.is_ascii_hexdigit())
    })
}

/// The host and repository prefix images are pushed under for a registry address. Docker Hub is
/// known by several hosts and an API path (`https://index.docker.io/v1/`), neither of which is part
/// of a repository name.
pub fn registry_prefix(url: &str) -> String {
    let url = url.trim();
    let address = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .trim_end_matches('/');
    let (host, path) = address.split_once('/').unwrap_or((address, ""));
    let hub = [
        "docker.io",
        "index.docker.io",
        "registry-1.docker.io",
        "registry.hub.docker.com",
    ]
    .iter()
    .any(|name| host.eq_ignore_ascii_case(name));
    if !hub {
        return address.to_owned();
    }
    match path
        .split('/')
        .filter(|part| !matches!(*part, "" | "v1" | "v2"))
        .collect::<Vec<_>>()
    {
        parts if parts.is_empty() => "docker.io".to_owned(),
        parts => format!("docker.io/{}", parts.join("/")),
    }
}

/// `sha256:...` out of `repo@sha256:...` entries of `RepoDigests`, for the repository of `target`.
pub fn digest_for(repo_digests: &[String], target: &str) -> Option<String> {
    let repository = repository_of(target);
    repo_digests.iter().find_map(|entry| {
        let (repo, digest) = entry.split_once('@')?;
        (repo == repository && digest.starts_with("sha256:")).then(|| digest.to_owned())
    })
}

/// `image` without its tag or digest; a registry port is not a tag.
pub fn repository_of(image: &str) -> &str {
    let name = image.split('@').next().unwrap_or(image);
    let last_slash = name.rfind('/').map_or(0, |index| index + 1);
    match name[last_slash..].find(':') {
        Some(colon) => &name[..last_slash + colon],
        None => name,
    }
}
