use laravel::http::{Next, Request, Response, StatusCode, header, middleware};
use laravel::prelude::*;

/// Refuses anything a browser sends. `Origin` is not compared with `Host`: in a DNS rebinding
/// attack both carry the attacker's domain.
#[middleware]
pub async fn reject_browser_origin(request: Request, next: Next) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}
