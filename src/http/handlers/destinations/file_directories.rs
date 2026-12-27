use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileChanged, StoreEntry, file_error};
use crate::models::{Destination, DestinationPolicy, User};
use crate::services::s3::files::ObjectPath;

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
        "destination.directory_created",
        path.clone(),
        |bucket| async move { bucket.create_folder(&target).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}
