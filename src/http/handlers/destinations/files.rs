//! The bucket browser of an S3 destination, answering with the server file manager's JSON. Buckets
//! hold database dumps, so every endpoint is for those who administer the destination, and every
//! change is audited. Object content is never recorded.

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use laravel::task;
use std::future::Future;

use crate::events::AuditRecorded;
use crate::http::dto::files::{
    DirectoryListing, FileChanged, FileEntry, FilePathQuery, FileType, StoreEntry, file_error,
};
use crate::models::{Destination, DestinationPolicy, User};
use crate::services::s3::files::{Bucket, Entry, Listing, ObjectPath, folder_path};
use crate::services::server::files::FileError;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<DirectoryListing>> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    let path = folder_path(query.file_path.as_deref().unwrap_or("/")).map_err(file_error)?;
    let bucket = Bucket::open(&destination).map_err(file_error)?;
    let listing = bucket.list(&path).await.map_err(file_error)?;

    Ok(Json(directory_listing(listing)))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    let target = ObjectPath::in_folder(&form.directory_path, &form.file_name).map_err(file_error)?;
    let path = target.as_str().to_owned();
    change(
        user,
        destination,
        "destination.file_created",
        path.clone(),
        |bucket| async move { bucket.create(&target, Vec::new()).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    let target = ObjectPath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(file_error)?;
    let path = target.as_str().to_owned();
    change(
        user,
        destination,
        "destination.file_deleted",
        path.clone(),
        |bucket| async move { bucket.remove(&target).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}

/// Runs one change and records it, whether or not the storage carried it out.
pub(super) async fn change<T, F>(
    user: User,
    destination: Destination,
    action: &str,
    detail: String,
    operation: impl FnOnce(Bucket) -> F,
) -> laravel::Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T, FileError>> + Send + 'static,
{
    let bucket = Bucket::open(&destination).map_err(file_error)?;
    // Spawned so leaving the page does not abandon a change halfway.
    let outcome = task::spawn(operation(bucket)).await?;

    let detail = match &outcome {
        Ok(_) => detail,
        Err(error) => format!("{detail} (failed: {error})"),
    };
    let detail: String = detail.chars().take(500).collect();
    AuditRecorded::emit(
        &user,
        action,
        "infrastructure",
        "destination",
        Some(&destination.name),
        Some(&detail),
    )
    .await;

    outcome.map_err(file_error)
}

/// A bucket has no modes, owners or links, so those fields are empty.
fn directory_listing(listing: Listing) -> DirectoryListing {
    let entry = |entry: Entry| FileEntry {
        usable: entry.usable,
        removable: entry.usable,
        file_type: if entry.folder {
            FileType::Directory
        } else {
            FileType::File
        },
        target_type: None,
        link_target: None,
        size: entry.size,
        mode: String::new(),
        owner: String::new(),
        group: String::new(),
        modified: entry.modified,
        warning: None,
        name: entry.name,
    };
    let mut entries: Vec<FileEntry> = listing.entries.into_iter().map(entry).collect();
    entries.sort_by_cached_key(|entry| {
        (
            !matches!(entry.file_type, FileType::Directory),
            entry.name.to_lowercase(),
        )
    });
    DirectoryListing {
        path: listing.path.as_str().to_owned(),
        warning: None,
        writable: true,
        truncated: listing.truncated,
        entries,
    }
}
