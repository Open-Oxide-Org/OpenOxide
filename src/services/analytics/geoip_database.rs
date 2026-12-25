//! The country database behind the traffic map. Traefik only knows a client's address, so unless
//! Cloudflare sends `CF-IPCountry`, nothing can be placed without one.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use laravel::cache;
use laravel::http::client;
use laravel::prelude::*;
use maxminddb::Reader;
use serde::Serialize;

use crate::config::analytics::Analytics;

/// DB-IP's free country database (CC BY 4.0): no account or licence key, one file per month.
const SOURCE: &str = "https://download.db-ip.com/free";
const REFRESH_AFTER: Duration = Duration::from_secs(30 * 86_400);
/// Well above the real file, so a bad response cannot fill the disk.
const MAX_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GeoipSource {
    /// The downloaded database, which its licence requires crediting.
    DbIp,
    /// The operator's own `OPENOXIDE_GEOIP_DB`.
    Custom,
}

fn custom_path() -> Option<PathBuf> {
    let path = laravel::config().section::<Analytics>().geoip_db.clone()?;
    Some(PathBuf::from(path)).filter(|path| !path.as_os_str().is_empty())
}

fn downloaded_path() -> PathBuf {
    laravel::config().app.storage_path("app/geoip/dbip-country-lite.mmdb")
}

pub fn path() -> PathBuf {
    custom_path().unwrap_or_else(downloaded_path)
}

/// The database lookups currently use, `None` while there is none.
pub fn source() -> Option<GeoipSource> {
    let source = if custom_path().is_some() {
        GeoipSource::Custom
    } else {
        GeoipSource::DbIp
    };
    path().is_file().then_some(source)
}

fn is_stale(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|file| file.modified())
        .map_or(true, |modified| modified.elapsed().is_ok_and(|age| age > REFRESH_AFTER))
}

/// Downloads the database when it is missing or a month old. A failure keeps the old file and is
/// retried an hour later.
pub async fn ensure() -> laravel::Result<()> {
    let enabled = laravel::config().section::<Analytics>().geoip_download;
    let target = downloaded_path();
    if custom_path().is_some() || !enabled || !is_stale(&target) {
        return Ok(());
    }

    cache::lock("geoip-download", 2.minutes())?
        .get(async || {
            if cache::get::<bool>("geoip-download-failed").await?.is_none()
                && let Err(error) = download(&target).await
            {
                tracing::warn!(%error, "GeoIP database was not downloaded");
                cache::put("geoip-download-failed", true, 1.hours()).await?;
            }
            Ok(())
        })
        .await?;
    Ok(())
}

/// Writes this month's database to `target`, or last month's while this one is not published.
pub async fn download(target: &Path) -> Result<(), String> {
    let now = laravel::now().strftime("%Y %m").to_string();
    let (year, month) = now
        .split_once(' ')
        .and_then(|(year, month)| Some((year.parse::<u16>().ok()?, month.parse::<u8>().ok()?)))
        .ok_or("the current month is unreadable")?;
    let previous = if month == 1 { (year - 1, 12) } else { (year, month - 1) };

    let mut failure = String::new();
    for (year, month) in [(year, month), previous] {
        let url = format!("{SOURCE}/dbip-country-lite-{year}-{month:02}.mmdb.gz");
        let response = client::get(&url)
            .timeout(20.seconds())
            .await
            .map_err(|error| error.to_string())?;
        if response.successful() {
            return install(response.bytes(), target).await;
        }
        failure = format!("{url} answered {}", response.status());
    }
    Err(failure)
}

async fn install(compressed: &[u8], target: &Path) -> Result<(), String> {
    let mut database = Vec::new();
    GzDecoder::new(compressed)
        .take(MAX_BYTES)
        .read_to_end(&mut database)
        .map_err(|error| error.to_string())?;
    Reader::from_source(database.as_slice()).map_err(|error| error.to_string())?;

    let directory = target.parent().ok_or("the database path has no directory")?;
    let partial = target.with_extension("partial");
    tokio::fs::create_dir_all(directory)
        .await
        .map_err(|error| error.to_string())?;
    tokio::fs::write(&partial, database)
        .await
        .map_err(|error| error.to_string())?;
    // A sync reading at the same time sees the old file or the new one, never half of one.
    tokio::fs::rename(&partial, target)
        .await
        .map_err(|error| error.to_string())
}
