//! Reading URLs that people type, which may lack a scheme.

use url::Url;

/// Parses `url`, reading a bare `host[:port][/path]` as HTTP.
pub fn parse_lenient(url: &str) -> Option<Url> {
    let url = url.trim();
    if url.contains("://") {
        Url::parse(url).ok()
    } else {
        Url::parse(&format!("http://{url}")).ok()
    }
}

/// The host alone: no scheme, credentials, port, path or IPv6 brackets.
pub fn host_of(url: &str) -> Option<String> {
    let url = parse_lenient(url)?;
    let host = url.host_str()?.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty()).then(|| host.to_string())
}
