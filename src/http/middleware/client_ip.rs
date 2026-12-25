use laravel::context::{self, Context};
use laravel::http::{Next, middleware};
use laravel::prelude::*;

const KEY: &str = "client_ip";

/// Keeps the client's address where the audit log can read it without every caller passing the request.
/// `request.ip()` follows `X-Forwarded-For` only through the proxies `OPENOXIDE_TRUST_PROXIES` allows.
#[middleware]
pub async fn remember_client_ip(request: Request, next: Next) -> Response {
    let ip = request.ip();
    if !ip.is_unspecified() {
        context::add_hidden(KEY, ip.to_string());
    }
    next.run(request).await
}

/// The address behind the current request. A queued job inherits the context values of the request
/// that dispatched it, but it runs later and on its own, so it has none.
pub fn client_ip() -> Option<String> {
    Context::current().filter(Context::is_request)?;
    context::get_hidden(KEY)
}
