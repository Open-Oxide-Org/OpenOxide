use laravel::auth::Authenticated;
use laravel::http::{Json, Query};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use laravel::url;
use serde::Serialize;

use crate::actions;
use crate::actions::git_providers::SECRET_KEYS;
pub(crate) use crate::actions::git_providers::ensure_enabled;
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::git_providers::{
    GitProviderView, GithubManifestCallbackQuery, SaveGitProvider, SshKeyOption, TestGitProviderInput,
    UpdateGitProvider,
};
use crate::http::handlers::git_provider_oauth;
use crate::models::{GitProvider, GitProviderPolicy, SshKey, User, Workspace};
use crate::services::git::listing::Repository;
use crate::services::git::{self, is_github_base_url};

pub(crate) fn to_view(p: GitProvider) -> GitProviderView {
    let get = |k: &str| p.config_json.get(k).filter(|v| !v.trim().is_empty()).cloned();
    let stored_secrets = SECRET_KEYS.iter().copied().filter(|key| get(key).is_some()).collect();
    let install_url = get("app_slug").and_then(|slug| github_install_url(p.url.as_deref(), &slug));
    GitProviderView {
        stored_secrets,
        email: get("email"),
        internal_url: get("internal_url"),
        group_name: get("group_name"),
        id: p.id,
        name: p.name,
        provider_type: p.provider_type,
        url: p.url,
        ssh_key_id: p.ssh_key_id,
        configured: p.configured,
        last_test_status: p.last_test_status,
        app_name: get("app_name"),
        app_id: get("app_id"),
        installation_id: get("installation_id"),
        install_url,
        client_id: get("client_id"),
        account_login: get("account_login"),
        account_avatar_url: get("account_avatar_url"),
        account_url: get("account_url"),
        account_type: get("account_type"),
        username: get("username"),
        workspace: get("workspace"),
        created_at: p.created_at,
        updated_at: p.updated_at,
    }
}

/// The providers to offer in the UI; a disabled kind stays stored but unlisted.
pub(crate) fn to_views(providers: Vec<GitProvider>) -> Vec<GitProviderView> {
    providers
        .into_iter()
        .filter(|provider| !git::is_disabled(&provider.provider_type))
        .map(to_view)
        .collect()
}

fn github_install_url(url: Option<&str>, slug: &str) -> Option<String> {
    let base = git::base_url("github", url)?;
    Some(format!("{base}/apps/{}/installations/new", urlencoding::encode(slug)))
}

const MANIFEST_STATE: &str = "github_manifest_state";

pub async fn index(Authenticated(user): Authenticated<User>, session: Session) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    // Reused across visits so a second tab doesn't invalidate a flow already on GitHub...
    let state = session.get::<String>(MANIFEST_STATE).unwrap_or_else(|| {
        let state = uuid::Uuid::new_v4().simple().to_string();
        session.put(MANIFEST_STATE, &state);
        state
    });

    let providers = GitProvider::query()
        .filter(crate::in_workspace!(GitProvider, scope))
        .order_by(GitProvider::id.desc())
        .get()
        .await?;

    let ssh_keys: Vec<SshKeyOption> = SshKey::query()
        .filter(crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
        .order_by(SshKey::name.asc())
        .get()
        .await?
        .into_iter()
        .map(|key| SshKeyOption {
            key_type: key.public_key.split_whitespace().next().map(str::to_string),
            id: key.id,
            name: key.name,
            fingerprint: key.fingerprint,
        })
        .collect();

    Ok(inertia::render(
        "GitProviders",
        props! {
            providers => to_views(providers),
            sshKeys => ssh_keys,
            manifestState => state,
            oauthRedirectUri => url::to(git_provider_oauth::CALLBACK_PATH),
            webhookBaseUrl => url::to("/webhooks"),
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveGitProvider>,
) -> laravel::Result<Redirect> {
    actions::git_providers::create(&user, &form).await?;

    Ok(redirect!(index).with("status", "Git provider added."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    git_provider: GitProvider,
    Valid(form): Valid<UpdateGitProvider>,
) -> laravel::Result<Redirect> {
    actions::git_providers::update(&user, git_provider, &form).await?;

    Ok(redirect!(index).with("status", "Git provider updated."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, git_provider: GitProvider) -> laravel::Result<Redirect> {
    let message = match actions::git_providers::delete(&user, git_provider).await? {
        Ok(()) => "Git provider deleted.".to_string(),
        Err(conflict) => format!("Delete failed: {conflict}"),
    };

    Ok(redirect!(index).with("status", message))
}

pub async fn github_manifest_callback(
    Authenticated(user): Authenticated<User>,
    session: Session,
    Query(query): Query<GithubManifestCallbackQuery>,
) -> laravel::Result<Redirect> {
    let expected = session.pull::<String>(MANIFEST_STATE);
    if expected.is_none() || expected != query.state {
        return Ok(redirect!(index).with("status", "GitHub setup link expired or is invalid. Start again."));
    }

    let is_code = |code: &&str| code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let Some(code) = query.code.as_deref().filter(is_code) else {
        return Ok(redirect!(index).with("status", "Missing GitHub manifest code."));
    };

    let gh_base = query
        .gh
        .as_deref()
        .unwrap_or("https://github.com")
        .trim_end_matches('/');
    if !is_github_base_url(gh_base) {
        return Ok(redirect!(index).with("status", "Invalid GitHub base URL."));
    }

    let conv = match git::exchange_github_manifest(gh_base, code).await {
        Ok(c) => c,
        Err(msg) => {
            return Ok(redirect!(index).with("status", msg));
        }
    };

    let install = conv
        .slug
        .as_deref()
        .and_then(|slug| github_install_url(Some(gh_base), slug));
    actions::git_providers::create_from_manifest(&user, gh_base, conv).await?;

    // A new App can reach no repository until it is installed.
    let redirect = install.map_or_else(|| redirect!(index), Redirect::to);

    Ok(redirect.with("status", "GitHub App created. Install it to give it repositories."))
}

pub async fn test_raw(
    Authenticated(_user): Authenticated<User>,
    Valid(form): Valid<TestGitProviderInput>,
) -> laravel::Result<Json<ConnectionTest>> {
    Ok(Json(actions::git_providers::test(&form).await?))
}

pub async fn test_saved(
    Authenticated(user): Authenticated<User>,
    git_provider: GitProvider,
) -> laravel::Result<Json<ConnectionTest>> {
    Ok(Json(actions::git_providers::test_saved(&user, git_provider).await?))
}

/// `error` explains an empty list, so the form can fall back to typing.
#[derive(Serialize)]
pub struct Listing<T> {
    items: Vec<T>,
    error: Option<String>,
}

impl<T> From<Result<Vec<T>, String>> for Listing<T> {
    fn from(result: Result<Vec<T>, String>) -> Self {
        match result {
            Ok(items) => Self { items, error: None },
            Err(error) => Self {
                items: Vec::new(),
                error: Some(error),
            },
        }
    }
}

#[laravel::query]
pub struct BranchesQuery {
    pub repo: Option<String>,
}

pub async fn repos(
    Authenticated(user): Authenticated<User>,
    mut git_provider: GitProvider,
) -> laravel::Result<Json<Listing<Repository>>> {
    user.authorize(GitProviderPolicy::view, &git_provider).await?;
    ensure_enabled(&git_provider.provider_type)?;

    let result = match git::oauth::ensure_fresh(&mut git_provider).await {
        Ok(()) => git::listing::repositories(&git_provider).await,
        Err(error) => Err(error),
    };

    Ok(Json(result.into()))
}

pub async fn branches(
    Authenticated(user): Authenticated<User>,
    mut git_provider: GitProvider,
    Query(query): Query<BranchesQuery>,
) -> laravel::Result<Json<Listing<String>>> {
    user.authorize(GitProviderPolicy::view, &git_provider).await?;
    ensure_enabled(&git_provider.provider_type)?;

    let repo = query
        .repo
        .as_deref()
        .filter(|repo| git::listing::is_repo_name(&git_provider.provider_type, repo));
    let result = match repo {
        Some(repo) => match git::oauth::ensure_fresh(&mut git_provider).await {
            Ok(()) => git::listing::branches(&git_provider, repo).await,
            Err(error) => Err(error),
        },
        None => Err("Pick a repository as owner/name.".to_string()),
    };

    Ok(Json(result.into()))
}
