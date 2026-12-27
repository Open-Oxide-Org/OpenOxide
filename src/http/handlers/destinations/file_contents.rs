use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileContents, FilePathQuery, FileSaved, UpdateFileContent, file_error};
use crate::models::{Destination, DestinationPolicy, User};
use crate::services::s3::files::{Bucket, ObjectPath};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileContents>> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    let path = ObjectPath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(file_error)?;
    let bucket = Bucket::open(&destination).map_err(file_error)?;
    let view = bucket.read(&path).await.map_err(file_error)?;

    Ok(Json(FileContents {
        path: view.path.as_str().to_owned(),
        size: view.size,
        mode: String::new(),
        modified: view.modified,
        warning: None,
        binary: view.text.is_none(),
        truncated: view.truncated,
        text: view.text,
        sha256: view.sha256,
    }))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Valid(form): Valid<UpdateFileContent>,
) -> laravel::Result<Json<FileSaved>> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    let path = ObjectPath::parse(&form.file_path).map_err(file_error)?;
    let text = form.file_text.unwrap_or_default();
    let expected = form.expected_sha256;
    let detail = format!("{} ({} bytes)", path.as_str(), text.len());
    let sha256 = change(
        user,
        destination,
        "destination.file_updated",
        detail,
        |bucket| async move { bucket.save(&path, &expected, text).await },
    )
    .await?;

    Ok(Json(FileSaved { sha256 }))
}
