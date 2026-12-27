//! Files the browser shows natively. Only these types are ever sent `inline`; the bytes are
//! whatever the host, container or bucket holds, so every such response is sandboxed.

use laravel::http::{Download, HeaderMap, HeaderValue, IntoResponse, Response, StatusCode, header};

use crate::http::dto::errors::ApiError;

const MIB: u64 = 1024 * 1024;

/// Stops a previewed SVG or PDF from running scripts or reaching the panel's origin.
const POLICY: &str = "sandbox; default-src 'none'";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewType {
    Png,
    Jpeg,
    Webp,
    Gif,
    Ico,
    Avif,
    Bmp,
    Svg,
    Mp3,
    Wav,
    Ogg,
    M4a,
    Flac,
    Aac,
    Mp4,
    Webm,
    Mov,
    Pdf,
}

impl PreviewType {
    pub fn from_path(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit_once('.')?;
        Some(match extension.to_ascii_lowercase().as_str() {
            "png" => Self::Png,
            "jpg" | "jpeg" => Self::Jpeg,
            "webp" => Self::Webp,
            "gif" => Self::Gif,
            "ico" => Self::Ico,
            "avif" => Self::Avif,
            "bmp" => Self::Bmp,
            "svg" => Self::Svg,
            "mp3" => Self::Mp3,
            "wav" => Self::Wav,
            "ogg" => Self::Ogg,
            "m4a" => Self::M4a,
            "flac" => Self::Flac,
            "aac" => Self::Aac,
            "mp4" => Self::Mp4,
            "webm" => Self::Webm,
            "mov" => Self::Mov,
            "pdf" => Self::Pdf,
            _ => return None,
        })
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Ico => "image/x-icon",
            Self::Avif => "image/avif",
            Self::Bmp => "image/bmp",
            Self::Svg => "image/svg+xml",
            Self::Mp3 => "audio/mpeg",
            Self::Wav => "audio/wav",
            Self::Ogg => "audio/ogg",
            Self::M4a => "audio/mp4",
            Self::Flac => "audio/flac",
            Self::Aac => "audio/aac",
            Self::Mp4 => "video/mp4",
            Self::Webm => "video/webm",
            Self::Mov => "video/quicktime",
            Self::Pdf => "application/pdf",
        }
    }

    pub fn max_bytes(self) -> u64 {
        match self {
            Self::Png | Self::Jpeg | Self::Webp | Self::Gif | Self::Ico | Self::Avif | Self::Bmp | Self::Svg => {
                20 * MIB
            }
            Self::Pdf => 25 * MIB,
            Self::Mp3
            | Self::Wav
            | Self::Ogg
            | Self::M4a
            | Self::Flac
            | Self::Aac
            | Self::Mp4
            | Self::Webm
            | Self::Mov => 100 * MIB,
        }
    }
}

pub fn too_large(max: u64) -> laravel::Error {
    ApiError::response(
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
        format!(
            "This file is over the {} MiB preview limit. Download it instead.",
            max / MIB
        ),
    )
}

/// A file already read from a server or container, honouring a single `Range`.
pub fn inline_bytes(kind: PreviewType, name: &str, mut bytes: Vec<u8>, request: &HeaderMap) -> Response {
    let size = bytes.len() as u64;
    let range = request
        .get(header::RANGE)
        .filter(|_| !request.contains_key(header::IF_RANGE))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| byte_range(value, size));

    let (status, content_range) = match range {
        None => (StatusCode::OK, None),
        Some(Ok((start, end))) => {
            bytes.truncate(end as usize + 1);
            bytes.drain(..start as usize);
            (StatusCode::PARTIAL_CONTENT, Some(format!("bytes {start}-{end}/{size}")))
        }
        Some(Err(())) => {
            bytes.clear();
            (StatusCode::RANGE_NOT_SATISFIABLE, Some(format!("bytes */{size}")))
        }
    };

    let length = bytes.len();
    let mut response = Download::new(name, bytes).into_response();
    *response.status_mut() = status;
    let headers = response.headers_mut();
    // Kept from the download, which already encodes any file name correctly.
    let disposition = headers
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| HeaderValue::from_str(&value.replacen("attachment", "inline", 1)).ok())
        .unwrap_or(HeaderValue::from_static("inline"));
    headers.insert(header::CONTENT_DISPOSITION, disposition);
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind.mime()));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    if let Some(content_range) = content_range.and_then(|value| HeaderValue::from_str(&value).ok()) {
        headers.insert(header::CONTENT_RANGE, content_range);
    }
    response
}

/// The first and last byte asked for. `None` for a header to ignore, `Err` for one that starts
/// past the end.
fn byte_range(value: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1);
    let (start, end) = if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        if suffix == 0 {
            return Some(Err(()));
        }
        (size.saturating_sub(suffix), last)
    } else {
        let end = match end {
            "" => last,
            end => last.map(|last| end.parse::<u64>().map_or(last, |end| end.min(last))),
        };
        (start.parse().ok()?, end)
    };
    Some(match end {
        Some(end) if start <= end => Ok((start, end)),
        _ => Err(()),
    })
}
