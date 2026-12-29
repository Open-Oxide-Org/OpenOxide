use std::collections::BTreeMap;
use std::ops::Range;

use super::env_syntax::{Read, env_line, is_env_name, pem, quoted, unescape_double, unquoted};
use super::{is_sensitive, unquote};

/// The one reader of `.env` text. It understands `export ` prefixes, ` #` comments, quoted values
/// that span lines, unquoted PEM blocks and the usual escapes inside double quotes. `$` is never
/// expanded, so a password such as `pa$$w` reaches the container as typed.
#[derive(Debug, Default)]
pub struct EnvFile {
    entries: Vec<EnvEntry>,
}

struct EnvEntry {
    key: String,
    value: String,
    /// The value as typed, without its quotes.
    raw: String,
    /// The lines after a quote or PEM block that is never closed; they may belong to the value.
    dangling: Option<String>,
    /// Which lines of the text hold this variable.
    lines: Range<usize>,
}

// Values are secrets more often than not.
impl std::fmt::Debug for EnvEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.key)
    }
}

impl EnvFile {
    pub fn parse(text: &str) -> Self {
        let lines: Vec<&str> = text.strip_prefix('\u{feff}').unwrap_or(text).lines().collect();
        let mut entries = Vec::new();
        let mut next = 0;
        while let Some(line) = lines.get(next) {
            let start = next;
            next += 1;
            let line = line.trim_start();
            if line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.strip_prefix("export ").unwrap_or(line).split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let value = value.trim_start();
            let rest = &lines[next..];
            let read = match value.chars().next() {
                Some(quote @ ('"' | '\'')) => quoted(quote, &value[1..], rest),
                _ if value.contains("-----BEGIN") && !value.contains("-----END") => pem(value, rest),
                _ => Read::Value(unquoted(value).to_string(), 0),
            };
            let (value, raw, dangling) = match read {
                Read::Value(raw, used) => {
                    next += used;
                    let value = match value.chars().next() {
                        Some('"') => unescape_double(&raw),
                        Some('\'') => raw.replace("\\'", "'"),
                        _ => raw.clone(),
                    };
                    (value, raw, None)
                }
                // Deploys carry on with the line as typed; see `named` for the cautious reading.
                Read::Unclosed => {
                    let literal = unquoted(value).to_string();
                    (literal.clone(), literal, Some(rest.join("\n")))
                }
            };
            entries.push(EnvEntry {
                key: key.to_string(),
                value,
                raw,
                dangling,
                lines: start..next,
            });
        }
        Self { entries }
    }

    /// `text` with the named variables set, or removed for `None`. Every other line stays as typed.
    /// `Err` says why the text cannot be edited safely; it never holds a value.
    pub fn edit(text: &str, changes: &BTreeMap<String, Option<String>>) -> Result<String, String> {
        if let Some(key) = changes.keys().find(|key| !is_env_name(key)) {
            return Err(format!("`{key}` is not a valid variable name."));
        }
        let file = Self::parse(text);
        if let Some(entry) = file.entries.iter().find(|entry| entry.dangling.is_some()) {
            return Err(format!("Close the value of `{}` before changing variables.", entry.key));
        }

        let mut expected = file.pairs();
        let mut pending = changes.clone();
        let mut edited = Vec::new();
        let mut entries = file.entries.iter().peekable();
        let lines: Vec<&str> = text.strip_prefix('\u{feff}').unwrap_or(text).lines().collect();
        let mut next = 0;
        while let Some(line) = lines.get(next) {
            let entry = entries.next_if(|entry| entry.lines.start == next);
            match entry.filter(|entry| changes.contains_key(&entry.key)) {
                Some(entry) => {
                    if let Some(Some(value)) = pending.remove(&entry.key) {
                        edited.push(env_line(&entry.key, &value));
                    }
                    next = entry.lines.end;
                }
                None => {
                    let end = entry.map_or(next + 1, |entry| entry.lines.end);
                    edited.push((*line).to_string());
                    edited.extend(lines[next + 1..end].iter().map(|line| (*line).to_string()));
                    next = end;
                }
            }
        }
        for (key, value) in &pending {
            if let Some(value) = value {
                edited.push(env_line(key, value));
            }
        }
        let mut edited = edited.join("\n");
        if text.ends_with('\n') && !edited.is_empty() {
            edited.push('\n');
        }

        for (key, value) in changes {
            match value {
                Some(value) => expected.insert(key.clone(), value.clone()),
                None => expected.remove(key),
            };
        }
        if Self::parse(&edited).pairs() != expected {
            return Err("These variables cannot be merged safely. Save the whole file instead.".to_string());
        }
        Ok(edited)
    }

    /// Every variable; a later line wins.
    pub fn pairs(&self) -> BTreeMap<String, String> {
        self.entries
            .iter()
            .map(|entry| (entry.key.clone(), entry.value.clone()))
            .collect()
    }

    /// The variables under names that are safe to show. After a value that is never closed nothing
    /// is read as a name, because it may be a piece of that secret.
    pub fn named(&self) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        for entry in &self.entries {
            if is_env_name(&entry.key) {
                let value = match &entry.dangling {
                    Some(rest) => format!("{}\n{rest}", entry.value),
                    None => entry.value.clone(),
                };
                found.insert(entry.key.clone(), value);
            }
            if entry.dangling.is_some() {
                break;
            }
        }
        found
    }

    /// What must be masked in a log: each value under a sensitive or non-trivial name, and every
    /// line of a value that spans several, since logs are printed line by line.
    pub fn secrets(&self) -> Vec<String> {
        let mut secrets = Vec::new();
        for entry in &self.entries {
            // An overridden line is still in the file, which a build or compose may print.
            let sensitive = is_sensitive(&entry.key);
            let value = unquote(&entry.value);
            // Short values under harmless names (`true`, `app`) would shred the log if masked.
            if !sensitive && value.len() < 8 {
                continue;
            }
            secrets.push(value);
            if entry.raw != entry.value {
                secrets.push(entry.raw.clone());
            }
            if entry.value.contains('\n') {
                let lines = entry.value.lines().chain(entry.raw.lines()).map(str::trim);
                secrets.extend(lines.filter(|line| line.len() >= 8).map(str::to_string));
            }
            // Any line after an unclosed secret may be part of it.
            if let Some(rest) = &entry.dangling
                && (sensitive || entry.value.contains("-----BEGIN"))
            {
                let rest = rest.lines().map(str::trim).filter(|line| line.len() >= 8);
                secrets.extend(rest.map(str::to_string));
            }
        }
        secrets.retain(|secret| secret.len() >= 3);
        secrets
    }
}
