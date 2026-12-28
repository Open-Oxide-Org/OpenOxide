use std::collections::BTreeMap;
use std::ops::Range;

use super::engine::Engine;
use crate::jobs::deploy_log::DeployLog;
use crate::jobs::deploy_service::deployment_env;
use crate::models::{Project, Service, ServiceKind};
use crate::services::vault;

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

/// One `.env` line that `EnvFile::parse` reads back as exactly `value`.
fn env_line(key: &str, value: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./:@-".contains(c);
    if value.chars().all(plain) && !value.contains("-----BEGIN") {
        return format!("{key}={value}");
    }
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("{key}=\"{escaped}\"")
}

enum Read {
    /// The value and how many further lines it used.
    Value(String, usize),
    Unclosed,
}

/// Reads up to the closing quote, which is followed by nothing but a comment. A value whose first
/// line already holds another quote stays on that line.
fn quoted(quote: char, first: &str, rest: &[&str]) -> Read {
    if let Some(end) = closing_quote(quote, first) {
        return Read::Value(first[..end].to_string(), 0);
    }
    let line = first.trim_end();
    // `'C:\'`: the last quote reads as escaped, yet the next line starts a new variable.
    let next_is_variable = rest
        .first()
        .and_then(|line| line.split_once('='))
        .is_some_and(|(key, _)| is_env_name(key.trim()));
    if let Some(inner) = line.strip_suffix(quote)
        && (rest.is_empty() || next_is_variable)
    {
        return Read::Value(inner.to_string(), 0);
    }
    if quotes(quote, line).next().is_some() {
        // Not one quoted value, so it is taken as typed.
        let typed = format!("{quote}{first}");
        return Read::Value(unquoted(&typed).to_string(), 0);
    }
    let mut value = first.to_string();
    for (index, line) in rest.iter().enumerate() {
        value.push('\n');
        if let Some(end) = closing_quote(quote, line) {
            value.push_str(&line[..end]);
            return Read::Value(value, index + 1);
        }
        value.push_str(line);
    }
    Read::Unclosed
}

/// Positions of `quote` that no backslash escapes.
fn quotes(quote: char, line: &str) -> impl Iterator<Item = usize> {
    let mut escaped = false;
    line.char_indices().filter_map(move |(at, c)| {
        let found = c == quote && !escaped;
        escaped = c == '\\' && !escaped;
        found.then_some(at)
    })
}

fn closing_quote(quote: char, line: &str) -> Option<usize> {
    quotes(quote, line).find(|at| {
        let after = &line[at + 1..];
        let trimmed = after.trim_start();
        trimmed.is_empty() || (trimmed.len() < after.len() && trimmed.starts_with('#'))
    })
}

fn pem(first: &str, rest: &[&str]) -> Read {
    let Some(end) = rest.iter().position(|line| line.contains("-----END")) else {
        return Read::Unclosed;
    };
    let mut value = first.trim_end().to_string();
    for line in &rest[..=end] {
        value.push('\n');
        value.push_str(line.trim_end());
    }
    Read::Value(value, end + 1)
}

fn unquoted(value: &str) -> &str {
    let comment = value.find(" #").into_iter().chain(value.find("\t#")).min();
    value[..comment.unwrap_or(value.len())].trim_end()
}

/// `\n`, `\r`, `\t`, `\"` and `\\`; any other backslash stays as typed.
fn unescape_double(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(escaped @ ('"' | '\\')) => out.push(escaped),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

pub(super) fn parse_env_pairs(env_text: &str) -> BTreeMap<String, String> {
    EnvFile::parse(env_text).pairs()
}

/// The variables of `.env` text under names that are safe to show.
pub fn named_env_values(env_text: &str) -> BTreeMap<String, String> {
    EnvFile::parse(env_text).named()
}

fn is_env_name(key: &str) -> bool {
    key.len() <= 128
        && key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Shared environment variables first, so the service's own lines win.
pub fn merge_env(shared: Option<&str>, local: Option<&str>) -> String {
    [shared, local].into_iter().flatten().collect::<Vec<_>>().join("\n")
}

fn is_sensitive(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    [
        "PASS",
        "SECRET",
        "TOKEN",
        "KEY",
        "AUTH",
        "CREDENTIAL",
        "DSN",
        "_URL",
        "_URI",
    ]
    .iter()
    .any(|marker| key.contains(marker))
}

/// Sensitive values written inline in a file, as `KEY: value` or `- KEY=value`.
pub(crate) fn inline_secrets(text: &str) -> impl Iterator<Item = String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim().trim_start_matches("- ").trim_matches(['"', '\'']);
            line.split_once(['=', ':'])
        })
        .filter(|(key, _)| is_sensitive(key))
        .map(|(_, value)| unquote(value))
        .filter(|value| value.len() >= 3)
}

fn unquote(value: &str) -> String {
    value.trim().trim_matches(['"', '\'']).to_string()
}

/// Every value that must never reach a deployment log.
pub(crate) fn secret_values(service: &Service, env_text: &str) -> Vec<String> {
    // Compose files may spell values inline, as `KEY: value` or `- KEY=value`.
    let inline = service.compose_yaml.iter().flat_map(|yaml| inline_secrets(yaml));
    let env = EnvFile::parse(env_text).secrets().into_iter();
    let password = service
        .db_password_encrypted
        .as_ref()
        .map(|password| password.as_str().to_string());
    let repo_credentials = service
        .repo_url
        .as_deref()
        .and_then(|url| url.split_once("://"))
        .and_then(|(_, rest)| rest.split('/').next()?.rsplit_once('@'))
        .map(|(credentials, _)| credentials.to_string());

    env.chain(inline)
        .chain(password)
        .chain(repo_credentials)
        .filter(|value| value.len() >= 3)
        .collect()
}

/// Container output with every known secret masked, cut to its last `max_bytes`. Fails rather than
/// returning text when the secrets cannot all be resolved.
pub(crate) async fn mask_container_logs(
    service: &Service,
    text: &str,
    max_bytes: usize,
) -> laravel::Result<(String, bool)> {
    let owner = Project::query().find_or_fail(service.project_id).await?.user_id;
    let (env_text, vault_secrets) = vault::resolve_references(owner, &deployment_env(service).await?)
        .await
        .map_err(laravel::Error::msg)?;
    let mut secrets = secret_values(service, &env_text);
    secrets.extend(vault_secrets.into_iter().filter(|secret| secret.len() >= 3));
    // Longest first, so a secret that contains another is masked whole.
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));

    let masked = DeployLog::new(0, secrets).redact(text);
    // Cut after masking, so a secret is never split into an unrecognized half.
    let start = masked.ceil_char_boundary(masked.len().saturating_sub(max_bytes));
    Ok((masked[start..].to_string(), start > 0))
}

/// Whether a password must be generated: the image refuses to boot without one, or (Redis) would run open to the network.
pub(crate) fn needs_password(service: &Service, env_text: &str) -> bool {
    if service.kind != ServiceKind::Database
        || service
            .db_password_encrypted
            .as_ref()
            .is_some_and(|password| !password.as_str().is_empty())
    {
        return false;
    }
    let Ok(engine) = Engine::of(service.db_kind.as_deref(), service.image.as_deref()) else {
        return false;
    };
    if matches!(engine, Engine::Redis) {
        return true;
    }
    let accepted = engine.password_variables();
    let env = parse_env_pairs(env_text);

    !accepted.is_empty() && !accepted.iter().any(|key| env.contains_key(*key))
}

pub(crate) fn generate_password() -> String {
    laravel::str::random(32)
}
