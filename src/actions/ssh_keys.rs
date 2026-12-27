//! SSH key operations shared by the dashboard and the API, each authorized and audited here.

use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::actions::servers::Conflict;
use crate::events::AuditRecorded;
use crate::http::dto::ssh_keys::{StoreSshKey, UpdateSshKey};
use crate::models::{AuditChange, GitProvider, Server, SshKey, SshKeyPolicy, User, Workspace};

// The RSA prime search is CPU-bound and would stall the async workers.
pub async fn generate_keypair(key_type: &'static str) -> laravel::Result<(String, String)> {
    tokio::task::spawn_blocking(move || os::ssh::generate_keypair(key_type))
        .await
        .map_err(|e| laravel::Error::msg(format!("Failed to generate SSH keypair: {e}")))?
        .map_err(|e| laravel::Error::msg(format!("Failed to generate SSH keypair: {e}")))
}

/// A key the user may assign elsewhere; the panel's own key is never offered.
pub async fn selectable_key(user: &User, key_id: u64) -> laravel::Result<SshKey> {
    let key = SshKey::query()
        .filter(SshKey::is_local.is_null())
        .find_or_fail(key_id)
        .await?;
    user.authorize(SshKeyPolicy::view, &key).await?;

    Ok(key)
}

/// The key already assigned to the server, if it has one.
pub async fn authorized_key(user: &User, server: &Server) -> laravel::Result<Option<SshKey>> {
    let Some(key_id) = server.ssh_key_id else {
        return Ok(None);
    };
    let key = SshKey::query().find_or_fail(key_id).await?;
    user.authorize(SshKeyPolicy::connect, &key).await?;

    Ok(Some(key))
}

pub async fn create(user: &User, form: &StoreSshKey) -> laravel::Result<SshKey> {
    let workspace = Workspace::active(user).await?;
    let scope = workspace.scope();
    let (private_key, raw_public_key) = match form.private_key.clone() {
        Some(private_key) if !form.generate => (private_key, form.public_key.clone().unwrap_or_default()),
        _ => generate_keypair("rsa2048").await?,
    };

    let (public_key, fingerprint) = match os::ssh::inspect_keypair(&private_key, &raw_public_key) {
        Ok(inspected) => inspected,
        Err(error) => invalid!(private_key => format!("Invalid SSH key: {error}")),
    };

    if SshKey::query()
        .filter(crate::in_workspace!(SshKey, scope) & SshKey::fingerprint.eq(&fingerprint))
        .exists()
        .await?
    {
        invalid!(name => "This SSH key is already saved.");
    }

    let key = create!(SshKey {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        name: &form.name,
        public_key: &public_key,
        private_key_encrypted: &private_key,
        fingerprint: Some(fingerprint),
    })
    .await?;

    AuditRecorded::emit(
        user,
        "ssh_key.created",
        "infrastructure",
        "ssh_key",
        Some(&form.name),
        None,
    )
    .await;

    Ok(key)
}

/// The algorithm and base64 body of an OpenSSH public key, ignoring the comment.
fn key_material(public_key: &str) -> Vec<&str> {
    public_key.split_whitespace().take(2).collect()
}

pub async fn update(user: &User, mut key: SshKey, form: &UpdateSshKey) -> laravel::Result<SshKey> {
    let workspace = Workspace::active(user).await?;
    let scope = workspace.scope();
    user.authorize(SshKeyPolicy::update, &key).await?;

    let before = key.clone();
    let new_private = form.private_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    let new_public = form.public_key.as_deref().map(str::trim).filter(|k| !k.is_empty());

    if new_private.is_some() || new_public.is_some() {
        let current_private = key.private_key_encrypted.to_string();
        let private_key = new_private.unwrap_or(current_private.as_str());
        // Replacing only the private key re-derives the public key unless one is supplied.
        let requested_public = new_public.unwrap_or("");

        let (public_key, fingerprint) = match os::ssh::inspect_keypair(private_key, requested_public) {
            Ok(inspected) => inspected,
            Err(error) => invalid!(private_key => format!("Invalid SSH key: {error}")),
        };

        let derived = match os::ssh::inspect_keypair(private_key, "") {
            Ok((derived, _)) => derived,
            Err(error) => invalid!(private_key => format!("Invalid SSH key: {error}")),
        };
        if key_material(&derived) != key_material(&public_key) {
            invalid!(public_key => "The public key does not match the private key.");
        }

        if SshKey::query()
            .filter(crate::in_workspace!(SshKey, scope) & SshKey::fingerprint.eq(&fingerprint) & SshKey::id.ne(key.id))
            .exists()
            .await?
        {
            invalid!(private_key => "This SSH key is already saved.");
        }

        update!(key {
            name: &form.name,
            public_key: &public_key,
            private_key_encrypted: private_key,
            fingerprint: Some(fingerprint),
        })
        .await?;
    } else {
        update!(key { name: &form.name }).await?;
    }

    AuditRecorded::emit_changed(
        user,
        "ssh_key.updated",
        "infrastructure",
        "ssh_key",
        Some(&form.name),
        None,
        AuditChange::between(&before, &key).await,
    )
    .await;

    Ok(key)
}

pub async fn delete(user: &User, key: SshKey) -> laravel::Result<Result<(), Conflict>> {
    user.authorize(SshKeyPolicy::delete, &key).await?;
    let servers = Server::query()
        .filter(Server::ssh_key_id.eq(Some(key.id)))
        .count()
        .await?;
    if servers > 0 {
        let message = format!("{servers} server(s) still use this key.");
        return Ok(Err(Conflict::new("ssh_key_used_by_servers", message)));
    }
    let providers = GitProvider::query()
        .filter(GitProvider::ssh_key_id.eq(Some(key.id)))
        .count()
        .await?;
    if providers > 0 {
        let message = format!("{providers} Git provider(s) still use this key.");
        return Ok(Err(Conflict::new("ssh_key_used_by_git_providers", message)));
    }
    let name = key.name.clone();
    key.delete().await?;

    AuditRecorded::emit(user, "ssh_key.deleted", "infrastructure", "ssh_key", Some(&name), None).await;

    Ok(Ok(()))
}
