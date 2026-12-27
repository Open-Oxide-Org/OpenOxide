//! Application archives uploaded for a Drop deployment: what they may contain, and where the build
//! starts inside them. Everything is checked before an archive is kept and again before it is
//! unpacked on a host.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, Cursor, Read};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use tar::{Builder, EntryType, Header};
use zip::ZipArchive;

use super::detect;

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

/// Collects what the entries say about the archive as a whole.
struct Survey {
    entries: usize,
    /// Bytes actually unpacked, never what the archive declares.
    unpacked: u64,
    limit: u64,
    first: Option<String>,
    mixed: bool,
    /// Manifest files near the top of the archive, by their full path.
    manifests: Vec<(String, String)>,
    paths: Vec<String>,
    /// Symbolic links by path, with their targets.
    links: HashMap<String, String>,
}

impl Survey {
    fn new(limit: u64) -> Self {
        Self {
            entries: 0,
            unpacked: 0,
            limit,
            first: None,
            mixed: false,
            manifests: Vec::new(),
            paths: Vec::new(),
            links: HashMap::new(),
        }
    }

    fn count(&mut self) -> Result<(), String> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err("The archive holds too many files.".to_string());
        }
        Ok(())
    }

    fn remaining(&self) -> u64 {
        self.limit - self.unpacked
    }

    fn unpack(&mut self, bytes: u64) -> Result<(), String> {
        if bytes > self.remaining() {
            return Err(TOO_LARGE.to_string());
        }
        self.unpacked += bytes;
        Ok(())
    }

    /// Records an entry, returning its normalized path; empty for the archive's own root.
    fn entry(&mut self, name: &str, directory: bool) -> Result<String, String> {
        self.count()?;
        let parts = components(name, "Archive entry")?;
        let Some(first) = parts.first() else {
            return Ok(String::new());
        };
        let path = parts.join("/");
        self.paths.push(path.clone());
        // Archivers add these beside the project; they are not part of it.
        if *first == "__MACOSX" || *first == "pax_global_header" || parts.last() == Some(&".DS_Store") {
            return Ok(path);
        }
        if parts.len() == 1 && !directory {
            self.mixed = true;
        }
        match &self.first {
            Some(root) if root != first => self.mixed = true,
            Some(_) => {}
            None => self.first = Some((*first).to_string()),
        }
        Ok(path)
    }

    /// No entry may be written through a link, and no link may lead out of the archive, directly
    /// or by way of another link.
    fn check_links(&self) -> Result<(), String> {
        if self.links.is_empty() {
            return Ok(());
        }
        let mut seen = HashSet::new();
        for path in &self.paths {
            let through_link = path
                .match_indices('/')
                .any(|(end, _)| self.links.contains_key(&path[..end]));
            if through_link || (!seen.insert(path) && self.links.contains_key(path)) {
                return Err(format!(
                    "The archive writes through a link (\"{}\").",
                    path.escape_debug()
                ));
            }
        }
        for (path, target) in &self.links {
            if !self.stays_inside(path, target) {
                return Err(format!(
                    "The link \"{}\" points outside the archive.",
                    path.escape_debug()
                ));
            }
        }
        Ok(())
    }

    fn stays_inside(&self, path: &str, target: &str) -> bool {
        if target.starts_with('/') || target.contains(['\\', '\0']) {
            return false;
        }
        let mut at: Vec<&str> = path.split('/').collect();
        at.pop();
        let parts = target.split('/').filter(|part| !part.is_empty() && *part != ".");
        for (index, part) in parts.enumerate() {
            if index > 0 && self.links.contains_key(&at.join("/")) {
                return false;
            }
            match part {
                ".." => {
                    if at.pop().is_none() {
                        return false;
                    }
                }
                _ => at.push(part),
            }
        }
        true
    }

    /// Whether the entry is a manifest file at the top of the project, whose content is wanted.
    fn wants(name: &str) -> bool {
        let parts: Vec<&str> = name
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        (1..=2).contains(&parts.len()) && parts.last().is_some_and(|file| detect::MANIFESTS.contains(file))
    }

    fn manifest(&mut self, path: &str, content: &[u8]) {
        self.manifests
            .push((path.to_string(), String::from_utf8_lossy(content).into_owned()));
    }

    fn finish(self, kind: ArchiveKind) -> Result<Inspected, String> {
        self.check_links()?;
        if self.entries == 0 || self.first.is_none() {
            return Err("The archive is empty.".to_string());
        }
        let root = self.first.filter(|_| !self.mixed);
        // The project's files sit beside each other: in the one directory, or at the top.
        let prefix = root.as_deref().map(|root| format!("{root}/")).unwrap_or_default();
        let manifests: Vec<(String, String)> = self
            .manifests
            .into_iter()
            .filter_map(|(name, content)| {
                let file = name.strip_prefix(&prefix)?;
                (!file.contains('/')).then(|| (file.to_string(), content))
            })
            .collect();
        Ok(Inspected {
            kind,
            root,
            framework: detect::detect_framework(&manifests),
        })
    }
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

fn header(kind: EntryType, size: u64, mode: u32, mtime: u64) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(kind);
    header.set_size(size);
    header.set_mode(mode & 0o777);
    header.set_mtime(mtime);
    header.set_uid(0);
    header.set_gid(0);
    header
}

/// The bytes of a path without its empty and `.` parts.
fn normalized(raw: &[u8]) -> PathBuf {
    let parts: Vec<&[u8]> = raw
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty() && *part != b".")
        .collect();
    PathBuf::from(OsString::from_vec(parts.join(&b'/')))
}

/// Writes exactly `size` bytes of `content`, failing when it holds fewer.
fn append(out: &mut Repacked, mut header: Header, path: &Path, content: impl Read, size: u64) -> Result<(), String> {
    let mut content = content.take(size);
    out.append_data(&mut header, path, &mut content).map_err(|_| DAMAGED)?;
    if content.limit() != 0 {
        return Err(DAMAGED.to_string());
    }
    Ok(())
}

/// Reads an entry to its end, returning how long it really is and, when asked, its content.
fn measure(reader: &mut impl Read, limit: u64, keep: bool) -> Result<(u64, Option<Vec<u8>>), String> {
    let mut reader = reader.take(limit.saturating_add(1));
    let mut content = keep.then(Vec::new);
    let mut chunk = [0u8; 16 * 1024];
    let mut size = 0u64;
    loop {
        let read = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(DAMAGED.to_string()),
        };
        size += read as u64;
        if size > MAX_MANIFEST_BYTES {
            content = None;
        }
        if let Some(content) = &mut content {
            content.extend_from_slice(&chunk[..read]);
        }
    }
    if size > limit {
        return Err(TOO_LARGE.to_string());
    }
    Ok((size, content))
}

fn walk_zip(bytes: &[u8], mut survey: Survey, mut out: Option<&mut Repacked>) -> Result<Inspected, String> {
    let broken = |_| "The zip archive is damaged.".to_string();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(broken)?;
    if zip.len() > MAX_ENTRIES {
        return Err("The archive holds too many files.".to_string());
    }
    // Zip stores local times without a zone, and some build tools refuse files dated 1970.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());

    for index in 0..zip.len() {
        let (name, directory, mode) = {
            let entry = zip.by_index_raw(index).map_err(broken)?;
            // Many Unix tools write UTF-8 names without flagging them as such.
            let name = match std::str::from_utf8(entry.name_raw()) {
                Ok(name) => name.to_string(),
                Err(_) => entry.name().map_err(broken)?.into_owned(),
            };
            if entry.encrypted() {
                return Err("Encrypted zip archives are not supported.".to_string());
            }
            // A link is a file whose content is its target, which is not read here.
            if entry.is_symlink() {
                return Err(format!(
                    "The zip holds a symbolic link (\"{}\"). Upload a .tar.gz, or remove the link.",
                    name.escape_debug()
                ));
            }
            let directory = name.ends_with('/');
            let fallback = if directory { 0o755 } else { 0o644 };
            let mode = entry.unix_mode().filter(|mode| mode & 0o777 != 0).unwrap_or(fallback);
            (name, directory, mode)
        };
        let path = survey.entry(&name, directory)?;
        let target = normalized(name.as_bytes());
        if directory {
            if let Some(out) = out.as_deref_mut().filter(|_| !path.is_empty()) {
                append(out, header(EntryType::Directory, 0, mode, now), &target, io::empty(), 0)?;
            }
            continue;
        }

        let unreadable = |error| format!("The zip entry \"{}\" cannot be read: {error}.", name.escape_debug());
        let wanted = Survey::wants(&name);
        let (size, content) = measure(
            &mut zip.by_index(index).map_err(unreadable)?,
            survey.remaining(),
            wanted,
        )?;
        survey.unpack(size)?;
        if let Some(content) = content {
            survey.manifest(&path, &content);
        }
        if let Some(out) = out.as_deref_mut().filter(|_| !path.is_empty()) {
            let entry = zip.by_index(index).map_err(unreadable)?;
            append(out, header(EntryType::Regular, size, mode, now), &target, entry, size)?;
        }
    }
    survey.finish(ArchiveKind::Zip)
}

/// Stops the tar reader once it has consumed its allowance.
struct Metered<R> {
    inner: R,
    allowance: Rc<Cell<u64>>,
}

impl<R: Read> Read for Metered<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let allowed = usize::try_from(self.allowance.get()).map_or(buffer.len(), |left| left.min(buffer.len()));
        if allowed == 0 && !buffer.is_empty() {
            return Err(io::Error::other("too much archive metadata"));
        }
        let read = self.inner.read(&mut buffer[..allowed])?;
        self.allowance.set(self.allowance.get() - read as u64);
        Ok(read)
    }
}

fn walk_tar(
    mut reader: impl Read,
    kind: ArchiveKind,
    mut survey: Survey,
    mut out: Option<&mut Repacked>,
) -> Result<Inspected, String> {
    let mut first = [0u8; TAR_BLOCK];
    if reader.read_exact(&mut first).is_err() || &first[257..262] != b"ustar" {
        return Err(NOT_AN_ARCHIVE.to_string());
    }
    let allowance = Rc::new(Cell::new(0));
    let mut archive = tar::Archive::new(Metered {
        inner: Cursor::new(first).chain(reader),
        allowance: allowance.clone(),
    });
    let mut entries = archive.entries().map_err(|_| DAMAGED)?;

    loop {
        allowance.set(MAX_METADATA_BYTES);
        let Some(entry) = entries.next() else {
            break;
        };
        let mut entry = entry.map_err(|_| DAMAGED)?;
        allowance.set(u64::MAX);

        let entry_type = entry.header().entry_type();
        if entry_type == EntryType::XGlobalHeader {
            survey.count()?;
            continue;
        }
        let raw = entry.path_bytes().into_owned();
        let name = String::from_utf8_lossy(&raw).into_owned();
        let size = entry.size();
        // Some writers leave these fields empty; neither is worth refusing an archive over.
        let mode = entry.header().mode().unwrap_or(0o644);
        let mtime = entry.header().mtime().unwrap_or(0);
        let target = normalized(&raw);

        match entry_type {
            EntryType::Regular | EntryType::Continuous => {
                let path = survey.entry(&name, false)?;
                survey.unpack(size)?;
                let content = if Survey::wants(&name) && size <= MAX_MANIFEST_BYTES {
                    let (read, content) = measure(&mut entry, size, true)?;
                    if read != size {
                        return Err(DAMAGED.to_string());
                    }
                    content
                } else {
                    None
                };
                if let Some(content) = &content {
                    survey.manifest(&path, content);
                }
                let header = header(EntryType::Regular, size, mode, mtime);
                match (out.as_deref_mut().filter(|_| !path.is_empty()), content) {
                    (Some(out), Some(content)) => append(out, header, &target, content.as_slice(), size)?,
                    (Some(out), None) => append(out, header, &target, &mut entry, size)?,
                    (None, Some(_)) => {}
                    (None, None) => {
                        if measure(&mut entry, size, false)?.0 != size {
                            return Err(DAMAGED.to_string());
                        }
                    }
                }
            }
            EntryType::Directory => {
                let path = survey.entry(&name, true)?;
                if let Some(out) = out.as_deref_mut().filter(|_| !path.is_empty()) {
                    append(out, header(entry_type, 0, mode, mtime), &target, io::empty(), 0)?;
                }
            }
            EntryType::Symlink => {
                let path = survey.entry(&name, false)?;
                let link = entry.link_name_bytes().ok_or(DAMAGED)?.into_owned();
                if path.is_empty() {
                    return Err(DAMAGED.to_string());
                }
                survey.links.insert(path, String::from_utf8_lossy(&link).into_owned());
                if let Some(out) = out.as_deref_mut() {
                    let link = OsString::from_vec(link);
                    out.append_link(&mut header(entry_type, 0, mode, mtime), &target, link)
                        .map_err(|_| DAMAGED)?;
                }
            }
            EntryType::Link => {
                return Err(format!("The archive holds a hard link (\"{}\").", name.escape_debug()));
            }
            _ => {
                return Err(format!(
                    "The archive holds a special file (\"{}\").",
                    name.escape_debug()
                ));
            }
        }
    }
    survey.finish(kind)
}

/// Removes a stored archive. A leftover file is only wasted space, so a failure is logged and not
/// returned.
pub async fn forget(path: &str) {
    if let Err(error) = laravel::storage::delete(path).await {
        tracing::warn!(%path, %error, "could not remove an uploaded archive");
    }
}
