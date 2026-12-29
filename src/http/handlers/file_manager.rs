//! The body shared by the file managers of servers, service containers and any other container.
//! Each handler authorizes and chooses the target; nothing here checks access.

use std::future::Future;

use laravel::http::{Download, IntoResponse, Json, Request, Response};
use os::dir::PinnedFailure;

use crate::http::dto::files::{
    DirectoryListing, FileChanged, FileContents, FileSaved, RenameEntry, StoreEntry, UpdateFileContent, UploadEntry,
};
use crate::http::dto::preview::{PreviewType, inline_bytes, too_large};
use crate::models::User;
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files::{self, FileError, FileSystem};

pub(super) trait FileTarget: Sized {
    type Fs: FileSystem + 'static;

    fn open(&self) -> impl Future<Output = laravel::Result<Self::Fs>> + Send;

    fn error(error: FileError) -> laravel::Error;

    /// Runs one change and records it, whether or not it was carried out.
    fn change<T, F>(
        self,
        user: User,
        action: &'static str,
        detail: String,
        operation: impl FnOnce(Self::Fs) -> F + Send,
    ) -> impl Future<Output = laravel::Result<T>> + Send
    where
        T: Send + 'static,
        F: Future<Output = Result<T, FileError>> + Send + 'static;
}

pub(super) async fn list<F: FileTarget>(
    target: F,
    file_path: Option<String>,
) -> laravel::Result<Json<DirectoryListing>> {
    let path = RemotePath::parse(file_path.as_deref().unwrap_or("/")).map_err(F::error)?;
    let fs = target.open().await?;
    let listing = files::list(&fs, &path).await.map_err(F::error)?;

    Ok(Json(listing.into()))
}

pub(super) async fn contents<F: FileTarget>(
    target: F,
    file_path: Option<String>,
) -> laravel::Result<Json<FileContents>> {
    let path = RemotePath::parse(file_path.as_deref().unwrap_or_default()).map_err(F::error)?;
    let fs = target.open().await?;
    let view = files::read(&fs, &path).await.map_err(F::error)?;

    Ok(Json(view.into()))
}

pub(super) async fn download<F: FileTarget>(
    target: F,
    file_path: Option<String>,
    inline: Option<bool>,
    request: Request,
) -> laravel::Result<Response> {
    let path = RemotePath::parse(file_path.as_deref().unwrap_or_default()).map_err(F::error)?;
    let fs = target.open().await?;
    let name = path.split().map_or("download", |(_, name)| name);

    let preview = inline.unwrap_or(false).then(|| PreviewType::from_path(name));
    if let Some(kind) = preview.flatten() {
        let max = kind.max_bytes().min(files::MAX_DOWNLOAD_BYTES);
        let bytes = files::download_within(&fs, &path, max)
            .await
            .map_err(|error| match error.failure() {
                Some(PinnedFailure::TooLarge) => too_large(max),
                _ => F::error(error),
            })?;
        return Ok(inline_bytes(kind, name, bytes, request.headers()));
    }

    let bytes = files::download(&fs, &path).await.map_err(F::error)?;

    // Never a type the browser would render: the file is whatever the host or container holds.
    Ok(Download::new(name, bytes)
        .content_type("application/octet-stream")
        .into_response())
}

pub(super) async fn create_file<F: FileTarget>(
    user: User,
    target: F,
    action: &'static str,
    form: StoreEntry,
) -> laravel::Result<Json<FileChanged>> {
    let directory = RemotePath::parse(&form.directory_path).map_err(F::error)?;
    let name = EntryName::parse(&form.file_name).map_err(F::error)?;
    let path = directory.join(&name).as_str().to_owned();
    target
        .change(user, action, path.clone(), |fs| async move {
            files::create_file(&fs, &directory, &name).await
        })
        .await?;

    Ok(Json(FileChanged { path }))
}

pub(super) async fn create_directory<F: FileTarget>(
    user: User,
    target: F,
    action: &'static str,
    form: StoreEntry,
) -> laravel::Result<Json<FileChanged>> {
    let directory = RemotePath::parse(&form.directory_path).map_err(F::error)?;
    let name = EntryName::parse(&form.file_name).map_err(F::error)?;
    let path = directory.join(&name).as_str().to_owned();
    target
        .change(user, action, path.clone(), |fs| async move {
            files::create_directory(&fs, &directory, &name).await
        })
        .await?;

    Ok(Json(FileChanged { path }))
}

pub(super) async fn destroy<F: FileTarget>(
    user: User,
    target: F,
    action: &'static str,
    file_path: Option<String>,
) -> laravel::Result<Json<FileChanged>> {
    let doomed = RemotePath::parse(file_path.as_deref().unwrap_or_default()).map_err(F::error)?;
    doomed.ensure_removable().map_err(F::error)?;
    let path = doomed.as_str().to_owned();
    target
        .change(user, action, path.clone(), |fs| async move {
            files::remove(&fs, &doomed).await
        })
        .await?;

    Ok(Json(FileChanged { path }))
}

pub(super) async fn rename<F: FileTarget>(
    user: User,
    target: F,
    action: &'static str,
    form: RenameEntry,
) -> laravel::Result<Json<FileChanged>> {
    let source = RemotePath::parse(&form.file_path).map_err(F::error)?;
    source.ensure_removable().map_err(F::error)?;
    let name = EntryName::parse(&form.new_name).map_err(F::error)?;
    let parent = source.split().map_or("/", |(parent, _)| parent);
    let renamed = RemotePath::parse(parent).map_err(F::error)?.join(&name);
    let path = renamed.as_str().to_owned();
    let detail = format!("{} to {path}", source.as_str());
    target
        .change(user, action, detail, |fs| async move {
            files::rename(&fs, &source, &name).await
        })
        .await?;

    Ok(Json(FileChanged { path }))
}

pub(super) async fn save<F: FileTarget>(
    user: User,
    target: F,
    action: &'static str,
    form: UpdateFileContent,
) -> laravel::Result<Json<FileSaved>> {
    let path = RemotePath::parse(&form.file_path).map_err(F::error)?;
    path.ensure_writable().map_err(F::error)?;
    let text = form.file_text.unwrap_or_default();
    let expected = form.expected_sha256;
    let detail = format!("{} ({} bytes)", path.as_str(), text.len());
    let sha256 = target
        .change(user, action, detail, |fs| async move {
            files::save(&fs, &path, &expected, &text).await
        })
        .await?;

    Ok(Json(FileSaved { sha256 }))
}

pub(super) async fn upload<F: FileTarget>(
    user: User,
    target: F,
    action: &'static str,
    form: UploadEntry,
) -> laravel::Result<Json<FileChanged>> {
    let directory = RemotePath::parse(&form.directory_path).map_err(F::error)?;
    // The client's name only ever names a new file inside `directory`, never a path.
    let name = EntryName::parse(form.upload.client_name()).map_err(F::error)?;
    let bytes = form.upload.bytes().await?;
    let path = directory.join(&name).as_str().to_owned();
    let detail = format!("{path} ({} bytes)", bytes.len());
    target
        .change(user, action, detail, |fs| async move {
            files::upload(&fs, &directory, &name, &bytes).await
        })
        .await?;

    Ok(Json(FileChanged { path }))
}
