use laravel::auth::Authenticated;
use laravel::http::Query;
use laravel::prelude::*;
use laravel::url;

use crate::events::AuditRecorded;
use crate::http::dto::git_providers::OauthCallbackQuery;
use crate::http::handlers::git_providers;
use crate::models::{GitProvider, GitProviderPolicy, User};
use crate::services::git;

const PENDING: &str = "git_oauth";
pub const CALLBACK_PATH: &str = "/git-providers/oauth/callback";

#[derive(serde::Serialize, serde::Deserialize)]
struct Pending {
    provider_id: u64,
    state: String,
    redirect_uri: String,
}

fn back(message: impl Into<String>) -> Redirect {
    redirect!(git_providers::index).with("status", message.into())
}

/// Sends the browser to the provider to approve access.
pub async fn create(
    Authenticated(user): Authenticated<User>,
    session: Session,
    git_provider: GitProvider,
) -> laravel::Result<Redirect> {
    user.authorize(GitProviderPolicy::update, &git_provider).await?;
    if git::is_disabled(&git_provider.provider_type) {
        return Ok(back(git::BITBUCKET_DISABLED));
    }

    let pending = Pending {
        provider_id: git_provider.id,
        state: uuid::Uuid::new_v4().simple().to_string(),
        redirect_uri: url::to(CALLBACK_PATH),
    };
    let target = match git::oauth::authorization_url(&git_provider, &pending.redirect_uri, &pending.state) {
        Ok(target) => target,
        Err(message) => return Ok(back(message)),
    };
    session.put(PENDING, &pending);

    Ok(Redirect::to(target))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    session: Session,
    Query(query): Query<OauthCallbackQuery>,
) -> laravel::Result<Redirect> {
    let Some(pending) = session
        .pull::<Pending>(PENDING)
        .filter(|pending| query.state.as_deref() == Some(pending.state.as_str()))
    else {
        return Ok(back("The sign-in link expired or is invalid. Start again."));
    };
    let Some(code) = query.code.as_deref().filter(|code| !code.is_empty()) else {
        return Ok(back("The provider did not authorize access."));
    };
    let mut git_provider = GitProvider::find_or_fail(pending.provider_id).await?;
    user.authorize(GitProviderPolicy::update, &git_provider).await?;
    if git::is_disabled(&git_provider.provider_type) {
        return Ok(back(git::BITBUCKET_DISABLED));
    }

    if let Err(message) = git::oauth::exchange_code(&mut git_provider, code, &pending.redirect_uri).await {
        return Ok(back(message));
    }
    AuditRecorded::emit(
        &user,
        "git_provider.connected",
        "infrastructure",
        "git_provider",
        Some(&git_provider.name),
        Some(&git_provider.provider_type),
    )
    .await;

    Ok(back("Git provider authorized."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut git_provider: GitProvider,
) -> laravel::Result<Redirect> {
    user.authorize(GitProviderPolicy::update, &git_provider).await?;
    if git::is_disabled(&git_provider.provider_type) {
        return Ok(back(git::BITBUCKET_DISABLED));
    }

    Ok(match git::oauth::refresh(&mut git_provider).await {
        Ok(()) => back("Access token refreshed."),
        Err(message) => back(message),
    })
}
