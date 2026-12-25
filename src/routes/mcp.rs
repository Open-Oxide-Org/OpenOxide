use laravel::auth::Authenticate;
use laravel::http::middleware::{LimitBody, Timeout};
use laravel::prelude::*;

use crate::http::guards::McpGuard;
use crate::http::handlers::mcp;
use crate::http::middleware::reject_browser_origin;
use crate::routes::mcp_limit;

/// Registered outside the `web` and `api` groups: no session or cookie takes part.
pub fn routes(route: &mut Router) {
    // The web fallback would answer these with 404, which old clients read as another transport.
    route.get("/mcp", mcp::method_not_allowed);
    route.delete("/mcp", mcp::method_not_allowed);
    route
        .post("/mcp", mcp::store)
        .middleware(reject_browser_origin)
        .middleware(Authenticate::via::<McpGuard>())
        .middleware(mcp_limit())
        .middleware(LimitBody::bytes(64 * 1024))
        // Restarts, stops and log reads wait on a remote host for up to a minute each.
        .middleware(Timeout::after(2.minutes()));
}
