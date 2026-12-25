use std::collections::BTreeMap;

use super::engine::Engine;
use crate::jobs::deploy_log::DeployLog;
use crate::jobs::deploy_service::deployment_env;
use crate::models::{Project, Service, ServiceKind};
use crate::services::vault;

/// Reads `.env` text the way dotenv does: `export ` prefixes, matching quotes around a value and a
/// ` #` comment after an unquoted one are dropped, so none of them reach the container. A `\'`
/// inside single quotes is an apostrophe, which is how vault secrets are written back.
pub(super) fn parse_env_pairs(env_text: &str) -> BTreeMap<String, String> {
    env_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.strip_prefix("export ").unwrap_or(line).split_once('='))
        .map(|(key, value)| (key.trim().to_string(), env_value(value.trim())))
        .filter(|(key, _)| !key.is_empty())
        .collect()
}

fn env_value(value: &str) -> String {
    for quote in ['"', '\''] {
        if let Some(inner) = value.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote)) {
            return match quote {
                '\'' => inner.replace("\\'", "'"),
                _ => inner.to_string(),
            };
        }
    }
    match value.find(" #") {
        Some(at) => value[..at].trim_end().to_string(),
        None => value.to_string(),
    }
}

/// The variables of `.env` text under names that are safe to show. A line inside a quoted value or a
/// PEM block belongs to the value above it, however much it looks like a name of its own.
pub fn named_env_values(env_text: &str) -> BTreeMap<String, String> {
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    let mut open: Option<(String, &str)> = None;
    for line in env_text.lines() {
        if let Some((key, end)) = &open {
            if let Some(value) = found.get_mut(key) {
                value.push('\n');
                value.push_str(line);
            }
            if line.contains(end) {
                open = None;
            }
            continue;
        }
        let line = line.trim();
        let Some((key, value)) = line.strip_prefix("export ").unwrap_or(line).split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if !is_env_name(key) {
            continue;
        }
        let end = match value.chars().next() {
            Some('"') if !value[1..].contains('"') => Some("\""),
            Some('\'') if !value[1..].contains('\'') => Some("'"),
            _ if value.contains("-----BEGIN") && !value.contains("-----END") => Some("-----END"),
            _ => None,
        };
        open = end.map(|end| (key.to_string(), end));
        found.insert(key.to_string(), env_value(value));
    }
    found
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

/// Every value that must never reach a deployment log.
pub(crate) fn secret_values(service: &Service, env_text: &str) -> Vec<String> {
    let unquote = |value: &str| value.trim().trim_matches(['"', '\'']).to_string();
    // Compose files may spell values inline, as `KEY: value` or `- KEY=value`.
    let inline = service
        .compose_yaml
        .iter()
        .flat_map(|yaml| yaml.lines())
        .filter_map(|line| {
            let line = line.trim().trim_start_matches("- ").trim_matches(['"', '\'']);
            line.split_once(['=', ':'])
        })
        .filter(|(key, _)| is_sensitive(key))
        .map(|(_, value)| unquote(value));
    // Short values under harmless names (`true`, `app`) would shred the log if masked.
    let env = parse_env_pairs(env_text)
        .into_iter()
        .map(|(key, value)| (is_sensitive(&key), unquote(&value)))
        .filter(|(sensitive, value)| *sensitive || value.len() >= 8)
        .map(|(_, value)| value);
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
