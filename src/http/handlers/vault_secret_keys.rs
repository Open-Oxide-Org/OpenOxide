use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::vault::SecretKeysQuery;
use crate::models::{User, VaultProvider, VaultProviderPolicy, Workspace};
use crate::services::vault::{
    self,
    listing::{self, Listing, Location},
};

/// The names a provider holds, never their values.
pub async fn index(
    Authenticated(user): Authenticated<User>,
    vault_provider: VaultProvider,
    Query(query): Query<SecretKeysQuery>,
) -> laravel::Result<Json<Listing>> {
    user.authorize(VaultProviderPolicy::update, &vault_provider).await?;
    let scope = Workspace::active(&user).await?.scope();
    VaultProvider::query()
        .filter(crate::in_workspace!(VaultProvider, scope) & VaultProvider::id.eq(vault_provider.id))
        .first()
        .await?
        .ok_or_else(|| laravel::abort(404))?;

    let connection = vault::Connection {
        provider_type: &vault_provider.provider_type,
        api_url: vault_provider.api_url.as_deref(),
        auth_token: &vault_provider.auth_token,
        namespace: vault_provider.namespace.as_deref(),
        config_json: vault_provider.config_json.as_deref(),
    };
    let location = Location {
        path: query.path.as_deref(),
        secret: query.secret.as_deref(),
    };
    Ok(Json(
        listing::list_keys(&vault_provider.name, &connection, location).await,
    ))
}
