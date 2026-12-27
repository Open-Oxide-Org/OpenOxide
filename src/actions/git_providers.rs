//! Git provider operations shared by the dashboard and the API, each authorized and audited here.

use std::collections::BTreeMap;

use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::actions::servers::Conflict;
use crate::actions::ssh_keys::selectable_key;
use crate::events::AuditRecorded;
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::git_providers::{SaveGitProvider, TestGitProviderInput, UpdateGitProvider};
use crate::models::{AuditChange, GitProvider, GitProviderPolicy, Scope, Service, User, Workspace};
use crate::services::git;

pub const SECRET_KEYS: &[&str] = &[
    "client_secret",
    "private_key",
    "secret",
    "access_token",
    "refresh_token",
    "app_password",
    "api_token",
    "webhook_secret",
    "ssh_private_key",
];

fn parse_config_map(raw: &str) -> BTreeMap<String, String> {
    serde_json::from_str::<BTreeMap<String, String>>(raw).unwrap_or_default()
}

fn is_configured(kind: &str, cfg: &BTreeMap<String, String>) -> bool {
    let has = |k: &str| cfg.get(k).is_some_and(|v| !v.trim().is_empty());
    match kind {
        "github" => has("access_token") || (has("app_id") && has("private_key")),
        "gitlab" | "gitea" => has("access_token"),
        "bitbucket" => has("api_token") || (git::app_password_username(cfg).is_some() && has("app_password")),
        _ => false,
    }
}

pub(crate) fn ensure_enabled(kind: &str) -> laravel::Result<()> {
    if git::is_disabled(kind) {
        invalid!(provider_type => git::BITBUCKET_DISABLED);
    }
    Ok(())
}

async fn audit(user: &User, action: &str, name: &str) {
    AuditRecorded::emit(user, action, "infrastructure", "git_provider", Some(name), None).await;
}

pub async fn create(user: &User, form: &SaveGitProvider) -> laravel::Result<GitProvider> {
    let workspace = Workspace::active(user).await?;
    let scope = workspace.scope();
    let provider_type = form.provider_type.as_deref().unwrap_or("github").to_ascii_lowercase();
    ensure_enabled(&provider_type)?;
    let mut name = match form.name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => name.to_string(),
        None => default_name(scope, &provider_type).await?,
    };
    let mut cfg = parse_config_map(form.config_json.as_deref().unwrap_or("{}"));
    let configured = is_configured(&provider_type, &cfg);
    if let Some(key_id) = form.ssh_key_id {
        selectable_key(user, key_id).await?;
    }

    if provider_type == "github"
        && cfg.get("access_token").is_some_and(|token| !token.trim().is_empty())
        && let Some(login) = fetch_github_account(form.url.as_deref(), &mut cfg).await
    {
        name = available_name(scope, 0, &login, &name).await?;
    }

    let provider = create!(GitProvider {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        name: &name,
        provider_type: &provider_type,
        url: form.url.as_deref(),
        ssh_key_id: form.ssh_key_id,
        config_json: &cfg,
        configured: configured,
    })
    .await?;

    audit(user, "git_provider.created", &name).await;

    Ok(provider)
}

/// Saves the GitHub App a manifest flow has just created on `gh_base`.
pub async fn create_from_manifest(
    user: &User,
    gh_base: &str,
    conv: git::GithubManifestConversion,
) -> laravel::Result<GitProvider> {
    let workspace = Workspace::active(user).await?;
    let scope = workspace.scope();

    let app_name = conv
        .name
        .or_else(|| conv.slug.clone())
        .unwrap_or_else(|| format!("github-app-{}", conv.id));
    // The code is spent, so a taken name must not lose the App's credentials.
    let taken = GitProvider::query()
        .filter(crate::in_workspace!(GitProvider, scope) & GitProvider::name.eq(app_name.as_str()))
        .exists()
        .await?;
    let mut name = if taken {
        format!("{app_name} ({})", conv.id)
    } else {
        app_name.clone()
    };

    let mut cfg = BTreeMap::new();
    if let Some(login) = conv.owner.and_then(|owner| store_account(owner, &mut cfg)) {
        name = available_name(scope, 0, &login, &name).await?;
    }
    cfg.insert("app_name".to_string(), app_name.clone());
    cfg.insert("app_id".to_string(), conv.id.to_string());
    if let Some(slug) = &conv.slug {
        cfg.insert("app_slug".to_string(), slug.clone());
    }
    if let Some(cid) = conv.client_id {
        cfg.insert("client_id".to_string(), cid);
    }
    if let Some(cs) = conv.client_secret {
        cfg.insert("client_secret".to_string(), cs);
    }
    if let Some(pem) = conv.pem {
        cfg.insert("private_key".to_string(), pem);
    }
    if let Some(ws) = conv.webhook_secret {
        cfg.insert("secret".to_string(), ws);
    }

    let provider = create!(GitProvider {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        name: &name,
        provider_type: "github",
        url: Some(gh_base.to_string()),
        config_json: &cfg,
        configured: true,
    })
    .await?;

    audit(user, "git_provider.created", &name).await;

    Ok(provider)
}

pub async fn update(
    user: &User,
    mut git_provider: GitProvider,
    form: &UpdateGitProvider,
) -> laravel::Result<GitProvider> {
    user.authorize(GitProviderPolicy::update, &git_provider).await?;

    let name = form
        .name
        .present()
        .cloned()
        .unwrap_or_else(|| git_provider.name.clone());
    let url = match form.url.present() {
        Some(sent) => sent.clone(),
        None => git_provider.url.clone(),
    };
    let provider_type = form
        .provider_type
        .as_deref()
        .unwrap_or(&git_provider.provider_type)
        .to_ascii_lowercase();
    ensure_enabled(&git_provider.provider_type)?;
    ensure_enabled(&provider_type)?;

    let mut existing = (*git_provider.config_json).clone();
    let incoming = parse_config_map(form.config_json.as_deref().unwrap_or("{}"));

    // A token typed in by hand replaces the OAuth grant, which would otherwise refresh over it.
    if incoming
        .get("access_token")
        .is_some_and(|token| !token.trim().is_empty())
    {
        existing.remove("refresh_token");
        existing.remove("expires_at");
    }

    for (k, v) in incoming {
        if SECRET_KEYS.contains(&k.as_str()) && v.trim().is_empty() {
            continue;
        }
        existing.insert(k, v);
    }

    let ssh_key_id = match form.ssh_key_id.present() {
        Some(sent) => {
            if let Some(key_id) = *sent {
                selectable_key(user, key_id).await?;
            }
            existing.remove("ssh_private_key");
            *sent
        }
        None => git_provider.ssh_key_id,
    };

    let configured = is_configured(&provider_type, &existing);

    let before = git_provider.clone();
    update!(git_provider {
        name: &name,
        provider_type: &provider_type,
        url: url.as_deref(),
        ssh_key_id: ssh_key_id,
        config_json: &existing,
        configured: configured,
        last_test_status: None::<String>,
        last_tested_at: None::<laravel::time::Timestamp>,
    })
    .await?;

    AuditRecorded::emit_changed(
        user,
        "git_provider.updated",
        "infrastructure",
        "git_provider",
        Some(&name),
        None,
        AuditChange::between(&before, &git_provider).await,
    )
    .await;

    Ok(git_provider)
}

pub async fn delete(user: &User, git_provider: GitProvider) -> laravel::Result<Result<(), Conflict>> {
    user.authorize(GitProviderPolicy::delete, &git_provider).await?;
    let services = Service::query()
        .filter(Service::git_provider_id.eq(Some(git_provider.id)))
        .count()
        .await?;
    if services > 0 {
        let message = format!("{services} service(s) still use this Git provider.");
        return Ok(Err(Conflict::new("git_provider_in_use", message)));
    }
    let name = git_provider.name.clone();
    git_provider.delete().await?;

    audit(user, "git_provider.deleted", &name).await;

    Ok(Ok(()))
}

/// Tests settings that may not be saved yet.
pub async fn test(form: &TestGitProviderInput) -> laravel::Result<ConnectionTest> {
    let provider_type = form.provider_type.as_deref().unwrap_or("github").to_ascii_lowercase();
    ensure_enabled(&provider_type)?;
    let cfg = parse_config_map(form.config_json.as_deref().unwrap_or("{}"));

    let outcome = git::probe_provider(&provider_type, form.url.as_deref(), &cfg).await;

    Ok(outcome.into())
}

/// Tests the stored settings and records the outcome.
pub async fn test_saved(user: &User, mut git_provider: GitProvider) -> laravel::Result<ConnectionTest> {
    user.authorize(GitProviderPolicy::update, &git_provider).await?;
    ensure_enabled(&git_provider.provider_type)?;

    let scope = Workspace::active(user).await?.scope();
    let outcome = match git::oauth::ensure_fresh(&mut git_provider).await {
        Ok(()) => {
            git::probe_provider(
                &git_provider.provider_type,
                git_provider.url.as_deref(),
                &git_provider.config_json,
            )
            .await
        }
        Err(error) => Err(error),
    };
    let result = ConnectionTest::from(outcome);
    let mut config = (*git_provider.config_json).clone();
    let mut name = git_provider.name.clone();
    if git_provider.provider_type == "github" && result.status() == "succeeded" {
        let first_fetch = config.get("account_login").is_none_or(|login| login.trim().is_empty());
        if let Some(login) = fetch_github_account(git_provider.url.as_deref(), &mut config).await
            && first_fetch
        {
            name = available_name(scope, git_provider.id, &login, &name).await?;
        }
    }
    update!(git_provider {
        name: &name,
        config_json: &config,
        last_test_status: Some(result.status()),
        last_tested_at: Some(laravel::now()),
    })
    .await?;

    Ok(result)
}

/// Stores the GitHub profile on `config` and returns its login.
async fn fetch_github_account(url: Option<&str>, config: &mut BTreeMap<String, String>) -> Option<String> {
    let account = git::github_account(url, config).await.ok()?;
    store_account(account, config)
}

fn store_account(account: git::GithubAccount, config: &mut BTreeMap<String, String>) -> Option<String> {
    let login = account.login.trim().to_string();
    if login.is_empty() {
        return None;
    }
    config.insert("account_login".into(), login.clone());
    for (key, value) in [
        ("account_avatar_url", account.avatar_url),
        ("account_url", account.html_url),
        ("account_type", account.kind),
    ] {
        match value {
            Some(value) => config.insert(key.into(), value),
            None => config.remove(key),
        };
    }
    Some(login)
}

/// The provider label, numbered when the workspace already has one with that name.
async fn default_name(scope: Scope, provider_type: &str) -> laravel::Result<String> {
    let label = match provider_type {
        "github" => "GitHub",
        "gitlab" => "GitLab",
        "bitbucket" => "Bitbucket",
        "gitea" => "Gitea",
        _ => "Git",
    };
    let mut name = label.to_string();
    let mut n = 1;
    while GitProvider::query()
        .filter(crate::in_workspace!(GitProvider, scope) & GitProvider::name.eq(name.as_str()))
        .exists()
        .await?
    {
        n += 1;
        name = format!("{label} {n}");
    }
    Ok(name)
}

/// `login`, unless another provider of the workspace already has that name.
async fn available_name(scope: Scope, provider_id: u64, login: &str, current: &str) -> laravel::Result<String> {
    let taken = GitProvider::query()
        .filter(
            crate::in_workspace!(GitProvider, scope) & GitProvider::name.eq(login) & GitProvider::id.ne(provider_id),
        )
        .exists()
        .await?;
    Ok(if taken { current.to_string() } else { login.to_string() })
}
