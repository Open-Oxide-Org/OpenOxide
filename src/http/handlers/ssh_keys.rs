use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::ssh_keys::{GenerateSshKey, GeneratedKeyPair, SshKeyDetails, StoreSshKey, UpdateSshKey};
use crate::models::{SshKey, SshKeyPolicy, User, Workspace};

pub async fn generate(
    Authenticated(_user): Authenticated<User>,
    Valid(body): Valid<GenerateSshKey>,
) -> laravel::Result<Json<GeneratedKeyPair>> {
    let key_type = match body.key_type.to_ascii_lowercase().as_str() {
        "ed25519" => "ed25519",
        _ => "rsa2048",
    };

    let (private_key, public_key) = actions::ssh_keys::generate_keypair(key_type).await?;

    Ok(Json(GeneratedKeyPair {
        private_key,
        public_key,
    }))
}

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let keys = SshKey::query()
        .filter(crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
        .order_by(SshKey::id.desc())
        .get()
        .await?;

    Ok(inertia::render("SshKeys", props! { keys => keys }))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreSshKey>,
) -> laravel::Result<Redirect> {
    actions::ssh_keys::create(&user, &form).await?;

    Ok(redirect!(index).with("status", "SSH key saved."))
}

pub async fn show(Authenticated(user): Authenticated<User>, key: SshKey) -> laravel::Result<Json<SshKeyDetails>> {
    user.authorize(SshKeyPolicy::view, &key).await?;

    Ok(Json(SshKeyDetails {
        id: key.id,
        name: key.name.clone(),
        public_key: key.public_key.clone(),
        private_key: key.private_key_encrypted.to_string(),
        fingerprint: key.fingerprint.clone(),
    }))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    key: SshKey,
    Valid(form): Valid<UpdateSshKey>,
) -> laravel::Result<Redirect> {
    actions::ssh_keys::update(&user, key, &form).await?;

    Ok(redirect!(index).with("status", "SSH key updated."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, key: SshKey) -> laravel::Result<Redirect> {
    let message = match actions::ssh_keys::delete(&user, key).await? {
        Ok(()) => "SSH key deleted.".to_string(),
        Err(conflict) => format!("Delete failed: {conflict}"),
    };

    Ok(redirect!(index).with("status", message))
}
