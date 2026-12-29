use std::cell::Cell;
use std::ffi::OsString;
use std::io::{self, Cursor, Read};
use std::os::unix::ffi::OsStringExt;
use std::rc::Rc;

use tar::EntryType;

use super::entry::{append, header, measure, normalized};
use super::survey::Survey;
use super::{
    ArchiveKind, DAMAGED, Inspected, MAX_MANIFEST_BYTES, MAX_METADATA_BYTES, NOT_AN_ARCHIVE, Repacked, TAR_BLOCK,
};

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

pub(super) fn walk_tar(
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
