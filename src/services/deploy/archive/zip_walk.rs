use std::io::{self, Cursor};
use std::time::{SystemTime, UNIX_EPOCH};

use tar::EntryType;
use zip::ZipArchive;

use super::entry::{append, header, measure, normalized};
use super::survey::Survey;
use super::{ArchiveKind, Inspected, MAX_ENTRIES, Repacked};

pub(super) fn walk_zip(bytes: &[u8], mut survey: Survey, mut out: Option<&mut Repacked>) -> Result<Inspected, String> {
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
