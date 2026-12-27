use laravel::auth::Authenticated;
use laravel::http::{IntoResponse, Response};
use laravel::prelude::*;

use crate::http::dto::files::{FilePathQuery, file_error};
use crate::http::dto::preview::{PreviewType, too_large};
use crate::models::{Destination, DestinationPolicy, User};
use crate::services::s3::files::{Bucket, ObjectPath};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Response> {
    user.authorize(DestinationPolicy::administer, &destination).await?;

    let path = ObjectPath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(file_error)?;
    let bucket = Bucket::open(&destination).map_err(file_error)?;

    let preview = query
        .inline
        .unwrap_or(false)
        .then(|| PreviewType::from_path(path.as_str()));
    if let Some(kind) = preview.flatten() {
        let max = kind.max_bytes();
        if bucket.size(&path).await.map_err(file_error)? > max {
            return Err(too_large(max));
        }
        // The disk's response carries `nosniff` and a `sandbox` policy of its own.
        return Ok(bucket.inline(&path)?.content_type(kind.mime()).into_response());
    }

    // Never a type the browser would render: the object is whatever was put there.
    Ok(bucket
        .download(&path)?
        .content_type("application/octet-stream")
        .into_response())
}
