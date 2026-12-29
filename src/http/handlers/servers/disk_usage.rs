//! Where a server's disk space went. It names every folder on the host, so only those who
//! administer the server may ask.

use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::disk::usage::{FolderUsage, MountUsage, UsageError};

use crate::http::dto::errors::ApiError;
use crate::http::dto::files::{FilePathQuery, file_error};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::disk_usage::{self, DiskUsageError};
use crate::services::server::file_policy::RemotePath;

pub async fn index(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<Vec<MountUsage>>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    Ok(Json(disk_usage::mounts(&server).await.map_err(refusal)?))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FolderUsage>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let path = RemotePath::parse(query.file_path.as_deref().unwrap_or("/")).map_err(file_error)?;
    Ok(Json(disk_usage::scan(&server, &path).await.map_err(refusal)?))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<StatusCode> {
    user.authorize(ServerPolicy::administer, &server).await?;
    disk_usage::cancel(server.id);

    Ok(StatusCode::NO_CONTENT)
}

fn refusal(error: DiskUsageError) -> laravel::Error {
    let error = match error {
        DiskUsageError::Files(error) => return file_error(error),
        other => other,
    };
    let (status, code) = match &error {
        DiskUsageError::Files(_) => unreachable!("answered above"),
        DiskUsageError::Busy => (StatusCode::CONFLICT, "scan_running"),
        DiskUsageError::Usage(UsageError::Cancelled) => (StatusCode::CONFLICT, "scan_cancelled"),
        DiskUsageError::Usage(UsageError::NotAFolder) => (StatusCode::NOT_FOUND, "folder_missing"),
        DiskUsageError::Usage(_) | DiskUsageError::Slow | DiskUsageError::Agent(_) => {
            (StatusCode::BAD_GATEWAY, "disk_usage_unavailable")
        }
    };
    ApiError::response(status, code, error.to_string())
}
