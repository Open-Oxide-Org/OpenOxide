#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    /// Sockets, pipes and devices: listed, never opened.
    Other,
}

impl EntryKind {
    fn from_find(letter: &[u8]) -> Self {
        match letter {
            b"f" => Self::File,
            b"d" => Self::Directory,
            b"l" => Self::Symlink,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    /// False when the name is not UTF-8, so `name` cannot be sent back to reach it.
    pub utf8: bool,
    pub kind: EntryKind,
    /// What a symlink leads to; `None` for other entries and for broken links.
    pub target_kind: Option<EntryKind>,
    pub link_target: Option<String>,
    pub size: u64,
    pub mode: u32,
    pub owner: String,
    pub group: String,
    /// Seconds since the Unix epoch.
    pub modified: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirListing {
    pub entries: Vec<DirEntry>,
    pub truncated: bool,
}

pub(super) const FIELDS: usize = 9;

fn number(field: &[u8]) -> Option<&str> {
    std::str::from_utf8(field).ok()
}

/// Reads `find -printf` records of [`FIELDS`] NUL-terminated fields, so no name can end one early.
pub fn parse_listing(output: &[u8], limit: usize) -> Option<DirListing> {
    let mut fields: Vec<&[u8]> = output.split(|byte| *byte == 0).collect();
    if fields.pop().is_some_and(|rest| !rest.is_empty()) || !fields.len().is_multiple_of(FIELDS) {
        return None;
    }
    let text = |field: &[u8]| String::from_utf8_lossy(field).into_owned();
    let (records, _) = fields.as_chunks::<FIELDS>();
    let truncated = records.len() > limit;
    let entries = records
        .iter()
        .take(limit)
        .map(|record| {
            let kind = EntryKind::from_find(record[0]);
            let link = kind == EntryKind::Symlink;
            Some(DirEntry {
                name: text(record[7]),
                utf8: std::str::from_utf8(record[7]).is_ok(),
                kind,
                target_kind: (link && !matches!(record[1], b"N" | b"L" | b"?"))
                    .then(|| EntryKind::from_find(record[1])),
                link_target: link.then(|| text(record[8])),
                size: number(record[2])?.parse().ok()?,
                mode: u32::from_str_radix(number(record[3])?, 8).ok()?,
                owner: text(record[4]),
                group: text(record[5]),
                modified: number(record[6])?.split('.').next()?.parse().ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(DirListing { entries, truncated })
}
