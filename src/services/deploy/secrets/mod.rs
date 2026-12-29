//! The secrets of a deployment: what `.env` text holds, and what must never reach a log.

mod env_file;
mod env_syntax;

use std::collections::BTreeMap;

pub use self::env_file::EnvFile;
use super::engine::Engine;
use crate::jobs::deploy_log::DeployLog;
use crate::jobs::deploy_service::deployment_env;
use crate::models::{Project, Service, ServiceKind};
use crate::services::vault;

pub(super) fn parse_env_pairs(env_text: &str) -> BTreeMap<String, String> {
    EnvFile::parse(env_text).pairs()
}

/// The variables of `.env` text under names that are safe to show.
pub fn named_env_values(env_text: &str) -> BTreeMap<String, String> {
    EnvFile::parse(env_text).named()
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
