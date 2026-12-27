use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileChanged, UploadEntry, file_error};
use crate::models::{Destination, DestinationPolicy, User};
use crate::services::s3::files::ObjectPath;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Valid(form): Valid<UploadEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    // The client's name only ever names a new object inside the folder, never a path.
    let target = ObjectPath::in_folder(&form.directory_path, form.upload.client_name()).map_err(file_error)?;
    let bytes = form.upload.bytes().await?.to_vec();
    let path = target.as_str().to_owned();
    let detail = format!("{path} ({} bytes)", bytes.len());
    change(
        user,
        destination,
        "destination.file_uploaded",
        detail,
        |bucket| async move { bucket.create(&target, bytes).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}
