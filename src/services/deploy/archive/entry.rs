//! Reading one entry's bytes, and writing it into the clean copy.

use std::ffi::OsString;
use std::io::{self, Read};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use tar::{EntryType, Header};

use super::{DAMAGED, MAX_MANIFEST_BYTES, Repacked, TOO_LARGE};

pub(super) fn header(kind: EntryType, size: u64, mode: u32, mtime: u64) -> Header {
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
pub(super) fn normalized(raw: &[u8]) -> PathBuf {
    let parts: Vec<&[u8]> = raw
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty() && *part != b".")
        .collect();
    PathBuf::from(OsString::from_vec(parts.join(&b'/')))
}

/// Writes exactly `size` bytes of `content`, failing when it holds fewer.
pub(super) fn append(
    out: &mut Repacked,
    mut header: Header,
    path: &Path,
    content: impl Read,
    size: u64,
) -> Result<(), String> {
    let mut content = content.take(size);
    out.append_data(&mut header, path, &mut content).map_err(|_| DAMAGED)?;
    if content.limit() != 0 {
        return Err(DAMAGED.to_string());
    }
    Ok(())
}

/// Reads an entry to its end, returning how long it really is and, when asked, its content.
pub(super) fn measure(reader: &mut impl Read, limit: u64, keep: bool) -> Result<(u64, Option<Vec<u8>>), String> {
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
