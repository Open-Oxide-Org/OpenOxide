//! What an archive's entries add up to, and the rules they must pass.

use std::collections::{HashMap, HashSet};

use super::{ArchiveKind, Inspected, MAX_ENTRIES, TOO_LARGE, components};
use crate::services::deploy::detect;

/// Collects what the entries say about the archive as a whole.
pub(super) struct Survey {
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
    pub(super) links: HashMap<String, String>,
}

impl Survey {
    pub(super) fn new(limit: u64) -> Self {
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

    pub(super) fn count(&mut self) -> Result<(), String> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err("The archive holds too many files.".to_string());
        }
        Ok(())
    }

    pub(super) fn remaining(&self) -> u64 {
        self.limit - self.unpacked
    }

    pub(super) fn unpack(&mut self, bytes: u64) -> Result<(), String> {
        if bytes > self.remaining() {
            return Err(TOO_LARGE.to_string());
        }
        self.unpacked += bytes;
        Ok(())
    }

    /// Records an entry, returning its normalized path; empty for the archive's own root.
    pub(super) fn entry(&mut self, name: &str, directory: bool) -> Result<String, String> {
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
    pub(super) fn wants(name: &str) -> bool {
        let parts: Vec<&str> = name
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        (1..=2).contains(&parts.len()) && parts.last().is_some_and(|file| detect::MANIFESTS.contains(file))
    }

    pub(super) fn manifest(&mut self, path: &str, content: &[u8]) {
        self.manifests
            .push((path.to_string(), String::from_utf8_lossy(content).into_owned()));
    }

    pub(super) fn finish(self, kind: ArchiveKind) -> Result<Inspected, String> {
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
