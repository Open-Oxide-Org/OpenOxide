//! Releases are announced by one Ed25519-signed manifest (a JWT), so a tampered download, mirror
//! or release asset is rejected before anything is installed.

use std::collections::BTreeMap;

use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use laravel::http::client;
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};

use super::channel::{self, MANIFEST_ASSET, RELEASES_API, STABLE_FEED, UpdateChannel};
use super::journal::unix_now;
use crate::config::update::Update;

const BUNDLED_KEY: &str = include_str!("../../../deploy/release.pub");
const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_LISTING_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub channel: UpdateChannel,
    pub published_at: i64,
    #[serde(default)]
    pub notes: String,
    /// Oldest version whose database this release can migrate.
    #[serde(default)]
    pub min_version: Option<String>,
    /// Binary tarballs keyed by architecture.
    #[serde(default)]
    pub artifacts: BTreeMap<String, Artifact>,
    /// Content-addressed panel image (`repo@sha256:…`).
    #[serde(default)]
    pub image: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Latest {
    /// The verified manifest and the signed token it came from.
    pub manifest: Option<Manifest>,
    pub token: Option<String>,
    pub checked_at: i64,
    pub error: Option<String>,
}

/// A `vX.Y.Z` or `vX.Y.Z-pre` tag; build metadata is refused.
pub fn parse_release(version: &str) -> Option<semver::Version> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let (core, pre) = version.split_at(version.find('-').unwrap_or(version.len()));
    // Releases have always been read leniently about `+1` and `01`, which SemVer refuses.
    let core = core
        .split('.')
        .map(|part| {
            let digits = part.strip_prefix('+').unwrap_or(part);
            match digits.trim_start_matches('0') {
                "" if !digits.is_empty() => "0",
                trimmed => trimmed,
            }
        })
        .collect::<Vec<_>>()
        .join(".");
    let parsed = semver::Version::parse(&format!("{core}{pre}")).ok()?;
    parsed.build.is_empty().then_some(parsed)
}

/// `(major, minor, patch)` of a stable `vX.Y.Z`.
pub fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    parse_release(version)
        .filter(|parsed| parsed.pre.is_empty())
        .map(|parsed| (parsed.major, parsed.minor, parsed.patch))
}

/// SemVer precedence, so `v0.2.0` supersedes `v0.2.0-beta.2`, which supersedes `v0.1.24`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!(
        (parse_release(candidate), parse_release(current)),
        (Some(candidate), Some(current)) if candidate > current
    )
}

/// Why `current` cannot move to this release, if it cannot.
pub fn incompatibility(manifest: &Manifest, current: &str) -> Option<String> {
    if !is_newer(&manifest.version, current) {
        return Some(format!("{} is not newer than {current}.", manifest.version));
    }
    let minimum = manifest.min_version.as_deref()?;
    let too_old = parse_release(current)
        .zip(parse_release(minimum))
        .is_none_or(|(a, b)| a < b);
    too_old.then(|| format!("{} can only upgrade from {minimum} or newer.", manifest.version))
}

pub fn public_key() -> Option<String> {
    laravel::config()
        .section::<Update>()
        .public_key
        .clone()
        .into_iter()
        .chain([BUNDLED_KEY.to_string()])
        .find_map(|key| pem(&key))
}

/// Accepts a PEM, a PEM with literal `\n` (as `.env` files hold it) or the bare base64 body.
fn pem(key: &str) -> Option<String> {
    let body: String = key
        .replace("\\n", "\n")
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#') && !line.starts_with("-----"))
        .collect();
    (!body.is_empty()).then(|| format!("-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----\n"))
}

pub fn verify(token: &str, public_key: &str) -> Result<Manifest, String> {
    let key = DecodingKey::from_ed_pem(public_key.as_bytes()).map_err(|e| format!("Invalid release key: {e}"))?;
    let mut validation = Validation::new(Algorithm::EdDSA);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    let manifest = jsonwebtoken::decode::<Manifest>(token.trim(), &key, &validation)
        .map_err(|e| format!("The release signature could not be verified: {e}"))?
        .claims;
    let channel = parse_release(&manifest.version).map(|version| match version.pre.is_empty() {
        true => UpdateChannel::Stable,
        false => UpdateChannel::Beta,
    });
    if channel != Some(manifest.channel) {
        return Err(format!("{} does not match its release channel.", manifest.version));
    }
    Ok(manifest)
}

pub fn sign(manifest: &Manifest, private_key_pem: &[u8]) -> Result<String, String> {
    let key = EncodingKey::from_ed_pem(private_key_pem).map_err(|e| format!("Invalid signing key: {e}"))?;
    jsonwebtoken::encode(&Header::new(Algorithm::EdDSA), manifest, &key).map_err(|e| e.to_string())
}

/// Each channel remembers its own result, so switching never offers the other one's release.
fn cache_key(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "update:latest",
        UpdateChannel::Beta => "update:latest:beta",
    }
}

pub async fn cached() -> Latest {
    cached_for(channel::effective_channel()).await
}

async fn cached_for(channel: UpdateChannel) -> Latest {
    laravel::cache::get(cache_key(channel))
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Fetches and verifies the feed. A failed check keeps the last verified release and says why.
pub async fn refresh() -> laravel::Result<Latest> {
    let channel = channel::effective_channel();
    let mut latest = cached_for(channel).await;
    latest.checked_at = unix_now();
    match fetch(channel).await {
        Ok((manifest, token)) => {
            latest.manifest = Some(manifest);
            latest.token = Some(token);
            latest.error = None;
        }
        Err(error) => {
            tracing::debug!(%error, "Update check failed");
            latest.error = Some(error);
        }
    }
    laravel::cache::put(cache_key(channel), latest.clone(), 30.days()).await?;
    Ok(latest)
}

async fn fetch(channel: UpdateChannel) -> Result<(Manifest, String), String> {
    let key = public_key().ok_or("No release signing key is configured, so releases cannot be verified.")?;
    match channel {
        UpdateChannel::Stable => {
            let feed = channel::feed_override().unwrap_or_else(|| STABLE_FEED.into());
            let token = download(&feed, MAX_MANIFEST_BYTES).await?;
            let manifest = verify(&token, &key)?;
            if manifest.channel != UpdateChannel::Stable {
                return Err(format!("{} is not a stable release.", manifest.version));
            }
            Ok((manifest, token))
        }
        UpdateChannel::Beta => newest_signed(&key).await,
    }
}

#[derive(Deserialize)]
struct PublishedRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

/// The highest version, pre-releases included, whose manifest verifies. Unsigned or forged ones
/// are passed over; an unreachable one is an error, so an older release is not offered in its place.
async fn newest_signed(key: &str) -> Result<(Manifest, String), String> {
    let listing = download(RELEASES_API, MAX_LISTING_BYTES).await?;
    let releases: Vec<PublishedRelease> =
        serde_json::from_str(&listing).map_err(|_| "The release list could not be read.".to_string())?;
    let mut candidates: Vec<_> = releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let version = parse_release(&release.tag_name)?;
            let asset = release.assets.into_iter().find(|asset| asset.name == MANIFEST_ASSET)?;
            Some((version, release.tag_name, asset.browser_download_url))
        })
        .collect();
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (_, tag, url) in candidates {
        let token = download(&url, MAX_MANIFEST_BYTES).await?;
        match verify(&token, key) {
            Ok(manifest) if manifest.version == tag => return Ok((manifest, token)),
            Ok(manifest) => {
                tracing::warn!(%tag, version = %manifest.version, "Release carries another version's manifest")
            }
            Err(error) => tracing::warn!(%tag, %error, "Skipped a release that does not verify"),
        }
    }
    Err("No signed release was found among the newest releases.".into())
}

async fn download(url: &str, limit: usize) -> Result<String, String> {
    let response = client::get(url)
        .await
        .map_err(|e| format!("Could not reach the release feed: {e}"))?;
    if !response.successful() {
        return Err(format!("The release feed answered {}.", response.status()));
    }
    if response.text().len() > limit {
        return Err("The release feed's answer is implausibly large.".into());
    }
    Ok(response.text().trim().to_string())
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    crate::services::agent::releases::hex_digest(bytes)
}
