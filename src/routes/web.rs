use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::http::middleware::PreventRequestForgery;
use laravel::prelude::*;

use crate::http::handlers::{
    auth, invitation_accepts, invitation_accounts, invitation_sessions, password_confirmations, password_resets,
    two_factor_challenges, webhooks, welcome, workflow_webhooks,
};
use crate::routes::{invitation_limit, password_confirmation_limit, webhook_limit};

pub fn routes(route: &mut Router) {
    route.get("/", welcome::show);
    route.redirect("/dashboard", "/overview");
    // Authenticated by the payload's signature or token rather than a session.
    route
        .post("/webhooks/github", webhooks::github)
        .middleware(webhook_limit())
        .without_middleware::<PreventRequestForgery>();
    route
        .post("/webhooks/gitlab", webhooks::gitlab)
        .middleware(webhook_limit())
        .without_middleware::<PreventRequestForgery>();
    route
        .post("/webhooks/gitea", webhooks::gitea)
        .middleware(webhook_limit())
        .without_middleware::<PreventRequestForgery>();
    route
        .post("/webhooks/bitbucket", webhooks::bitbucket)
        .middleware(webhook_limit())
        .without_middleware::<PreventRequestForgery>();

    route
        .post("/webhooks/workflows/{hash}", workflow_webhooks::store)
        .middleware(webhook_limit())
        .without_middleware::<PreventRequestForgery>();

    route.get("/invitations/{token}", invitation_accepts::show);

    route.middleware(RedirectIfAuthenticated).group(|route| {
        route
            .post("/invitations/{token}/account", invitation_accounts::store)
            .middleware(invitation_limit());
        route.post("/invitations/{token}/session", invitation_sessions::store);
        route.get("/login", auth::show_login);
        route.post("/login", auth::login);
        route.get("/two-factor-challenge", two_factor_challenges::create);
        route.post("/two-factor-challenge", two_factor_challenges::store);
        route.get("/register", auth::show_register);
        route.post("/register", auth::register);
        route.get("/forgot-password", password_resets::create);
        route.post("/forgot-password", password_resets::store);
        route.get("/reset-password/{token}", password_resets::edit);
        route.post("/reset-password", password_resets::update);
    });

    route.middleware(Authenticate).group(|route| {
        route.post("/logout", auth::logout);
        route.get("/confirm-password", password_confirmations::create);
        route
            .post("/confirm-password", password_confirmations::store)
            .middleware(password_confirmation_limit());

        super::projects::routes(route);
        super::infrastructure::routes(route);
        super::integrations::routes(route);
        super::settings::routes(route);

        #[cfg(debug_assertions)]
        {
            use crate::http::handlers::dev_db;
            route.get("/dev/db", dev_db::index);
            route.get("/dev/db/tables/{name}", dev_db::show);
            route.post("/dev/db/query", dev_db::query);
            route.post("/dev/db/decrypt", dev_db::decrypt);
            route.get("/dev/db/objects", dev_db::objects);
            route.delete("/dev/db/objects", dev_db::destroy);
            route.get("/dev/db/definition", dev_db::definition);
            route.post("/dev/db/truncations", dev_db::truncate);
        }

        #[cfg(feature = "devtools")]
        {
            use crate::http::handlers::dev_inspector;
            route.get("/dev/inspector", dev_inspector::index);
            route.get("/dev/inspector/feed", dev_inspector::feed);
            route.get("/dev/inspector/traces/{id}", dev_inspector::show);
            route.delete("/dev/inspector/traces", dev_inspector::destroy);
            route.get("/dev/inspector/queues", dev_inspector::queues);
            route.post("/dev/inspector/queues/retries", dev_inspector::retry);
            route.delete("/dev/inspector/queues/failed/{id}", dev_inspector::forget);
            route.delete("/dev/inspector/queues/tests", dev_inspector::clear_tests);
            route.get("/dev/inspector/channels", dev_inspector::channels);
            route.get("/dev/inspector/agents", dev_inspector::agents);
            route.post("/dev/inspector/probes", dev_inspector::probe);
        }
    });

    route
        .fallback(async || laravel::abort(404))
        .without_middleware::<PreventRequestForgery>();
}
