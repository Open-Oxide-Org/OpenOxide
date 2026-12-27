use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileChanged, RenameEntry, file_error};
use crate::models::{Destination, DestinationPolicy, User};
use crate::services::s3::files::ObjectPath;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Valid(form): Valid<RenameEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    let source = ObjectPath::parse(&form.file_path).map_err(file_error)?;
    let target = source.sibling(&form.new_name).map_err(file_error)?;
    let path = target.as_str().to_owned();
    let detail = format!("{} to {path}", source.as_str());
    change(
        user,
        destination,
        "destination.file_renamed",
        detail,
        |bucket| async move { bucket.rename(&source, &target).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}
