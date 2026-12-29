//! Application archives uploaded for a Drop deployment: what they may contain, and where the build
//! starts inside them. Everything is checked before an archive is kept and again before it is
//! unpacked on a host.

mod entry;
mod survey;
mod tar_walk;
mod zip_walk;

use std::io;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use tar::Builder;

use self::survey::Survey;
use self::tar_walk::walk_tar;
use self::zip_walk::walk_zip;

/// What a browser may upload.
pub const MAX_ARCHIVE_BYTES: usize = 100 * 1024 * 1024;

/// A small archive can declare far more data than it holds.
const MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

const MAX_ENTRIES: usize = 100_000;

const MAX_NAME_BYTES: usize = 4096;

const TAR_BLOCK: usize = 512;

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// What the tar reader may consume between two entries: headers, long names and pax records.
const MAX_METADATA_BYTES: u64 = 1024 * 1024;

const NOT_AN_ARCHIVE: &str = "Upload a .zip, .tar, .tar.gz or .tgz archive.";

const DAMAGED: &str = "The archive is truncated or damaged.";

const TOO_LARGE: &str = "The archive unpacks to more than 2 GB.";

/// The clean copy of an archive that is sent to a host.
type Repacked = Builder<GzEncoder<Vec<u8>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
}

impl ArchiveKind {
    /// Decided by the file's first bytes, never by its name.
    pub fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"PK\x03\x04") {
            Some(Self::Zip)
        } else if bytes.starts_with(&[0x1f, 0x8b]) {
            Some(Self::TarGz)
        } else if bytes.get(257..262) == Some(b"ustar".as_slice()) {
            Some(Self::Tar)
        } else {
            None
        }
    }

    /// The kind a stored archive's name says it is.
    pub fn of_path(path: &str) -> Option<Self> {
        [Self::Zip, Self::TarGz, Self::Tar]
            .into_iter()
            .find(|kind| path.ends_with(&format!(".{}", kind.extension())))
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Inspected {
    pub kind: ArchiveKind,
    /// The one directory everything unpacks into, when there is one.
    pub root: Option<String>,
    /// The framework preset the project's manifest files point to.
    pub framework: Option<&'static str>,
}

/// Where a build starts, relative to the archive's root. Refused when it can leave the archive.
pub fn build_path(path: &str) -> Result<String, String> {
    let path = path.trim().trim_matches('/');
    let parts = components(path, "Build path")?;
    Ok(parts.join("/"))
}

/// `name` split into the directories and file it names; `.` parts and empty parts are dropped.
fn components<'a>(name: &'a str, what: &str) -> Result<Vec<&'a str>, String> {
    let refused = |reason: &str| Err(format!("{what} \"{}\" {reason}.", name.escape_debug()));
    if name.len() > MAX_NAME_BYTES {
        return refused("is too long");
    }
    if name.contains(['\\', '\0']) {
        return refused("contains a backslash or NUL byte");
    }
    if name.starts_with('/') {
        return refused("is absolute");
    }
    let parts: Vec<&str> = name
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.contains(&"..") {
        return refused("leaves the archive");
    }
    if parts.first().is_some_and(|part| part.len() == 2 && part.ends_with(':')) {
        return refused("names a drive");
    }
    Ok(parts)
}

pub fn inspect(bytes: &[u8]) -> Result<Inspected, String> {
    inspect_with_limit(bytes, MAX_UNPACKED_BYTES)
}

/// [`inspect`] with another cap on the unpacked bytes.
pub fn inspect_with_limit(bytes: &[u8], limit: u64) -> Result<Inspected, String> {
    walk(bytes, limit, None)
}

/// A clean `.tar.gz` holding only the entries that passed the checks, so that a host never parses
/// what was uploaded.
pub fn repack(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let failed = |error: io::Error| format!("The archive could not be repacked: {error}");
    let mut out = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    walk(bytes, MAX_UNPACKED_BYTES, Some(&mut out))?;
    out.into_inner().and_then(GzEncoder::finish).map_err(failed)
}

fn walk(bytes: &[u8], limit: u64, out: Option<&mut Repacked>) -> Result<Inspected, String> {
    let survey = Survey::new(limit);
    match ArchiveKind::detect(bytes).ok_or(NOT_AN_ARCHIVE)? {
        ArchiveKind::Zip => walk_zip(bytes, survey, out),
        ArchiveKind::Tar => walk_tar(bytes, ArchiveKind::Tar, survey, out),
        ArchiveKind::TarGz => walk_tar(GzDecoder::new(bytes), ArchiveKind::TarGz, survey, out),
    }
}

/// Removes a stored archive. A leftover file is only wasted space, so a failure is logged and not
/// returned.
pub async fn forget(path: &str) {
    if let Err(error) = laravel::storage::delete(path).await {
        tracing::warn!(%path, %error, "could not remove an uploaded archive");
    }
}
