use laravel::foundation::{ApplicationBuilder, Host};
use laravel::head::Head;
use laravel::http::middleware::TrimStrings;
use laravel::prelude::*;
use laravel::{Application, inertia, model};

use crate::actions::{recovery, system_update};
use crate::http::dto::errors::ApiError;
use crate::http::dto::files::UNTRIMMED;
use crate::http::middleware::{
    EncryptHistoryOnHttps, HandleInertiaRequests, StrictTransportSecurity, cache_build_assets, compress_build_assets,
    remember_client_ip, reverb_proxy, security_headers, update_hold, vite_proxy,
};
use crate::models::User;
use crate::routes;
use crate::services::agent::{self, AgentRegistry};
use crate::services::dns::Dns;
use crate::services::server;
use crate::services::server::containers::SshPublishers;
use crate::services::update::{self, release};

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    let app = Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_config(crate::config::broadcasting::use_internal_reverb)
        .with_services(|app| {
            app.instance(AgentRegistry::default());
            app.instance(Dns::default());
            app.instance(SshPublishers::default());
        })
        .with_ticks(|ticks, _| {
            ticks
                .every(30.seconds(), agent::record_panel_start)
                .name("agent-panel-started")
                .immediately()
                .when(in_panel_process);
            ticks
                .every(1.minutes(), recover_stale_work)
                .name("stale-work-recovery")
                .immediately()
                .when(in_panel_process);
            ticks
                .every(15.seconds(), maintain_agent_links)
                .name("agent-links")
                .immediately()
                .when(in_panel_process);
            ticks
                .every(1.seconds(), server::containers::publish_over_ssh)
                .name("container-usage-ssh")
                .when(in_panel_process);
            ticks
                .every(1.hour(), check_for_updates)
                .name("update-check")
                .immediately()
                .when(in_panel_process);
            ticks
                .every(10.seconds(), system_update::finish_agents)
                .name("update-agents")
                .when(in_panel_process);
        })
        .with_errors(|errors, _| ApiError::register(errors))
        .with_head(|head, _| {
            head.defaults(
                Head::new().description("OpenOxide is a self-hosted platform to deploy apps and databases over SSH."),
            );
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .routes(routes::mcp::routes)
                .channels(routes::channels::routes)
                .health("/up");
        })
        .with_middleware(|middleware, _| {
            // The panel is reached by IP, localhost or any domain, so it can't pin Host to APP_URL.
            middleware.trust_hosts(["*"]);
            // File names and contents are exact; a trimmed final newline would corrupt a save.
            middleware.replace(TrimStrings::except(UNTRIMMED));
            // Set where a tunnel or reverse proxy fronts the panel, so redirects keep its https scheme.
            if let Ok(proxies) = std::env::var("OPENOXIDE_TRUST_PROXIES")
                && let Err(error) = middleware.try_trust_proxies(proxies.split(','))
            {
                tracing::warn!(%error, "Ignoring OPENOXIDE_TRUST_PROXIES");
            }
            middleware.append(remember_client_ip);
            middleware.append(laravel::http::layer(compress_build_assets()));
            middleware.append(laravel::http::layer(axum::middleware::from_fn(cache_build_assets)));
            middleware.append(laravel::http::layer(axum::middleware::from_fn(security_headers)));
            middleware.append(laravel::http::layer(axum::middleware::from_fn(update_hold)));
            middleware.append(laravel::http::layer(axum::middleware::from_fn(reverb_proxy)));
            middleware.append(laravel::http::layer(axum::middleware::from_fn(vite_proxy)));
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests));
                web.append(EncryptHistoryOnHttps);
                web.append(StrictTransportSecurity);
            });
        });
    #[cfg(feature = "devtools")]
    let app = crate::services::devtools::install(app);
    app
}

/// `serve:all` runs the server, workers and scheduler as one application, which starts its ticks once
/// for whichever of them gets there first, so the host alone does not identify the panel.
pub fn runs_panel_ticks(host: &Host, command: Option<&str>) -> bool {
    host.is_server() || command == Some("serve:all")
}

fn in_panel_process(host: &Host) -> bool {
    runs_panel_ticks(host, std::env::args().nth(1).as_deref())
}

/// Hosts write to the database once connected, so their links wait out an unproven update.
async fn maintain_agent_links() -> laravel::Result<()> {
    if update::store().is_held() {
        return Ok(());
    }
    agent::link::maintain().await
}

/// Waits out an unproven update, like everything else that writes.
async fn recover_stale_work() -> laravel::Result<()> {
    if update::store().is_held() {
        return Ok(());
    }
    recovery::recover_stale().await
}

/// Skipped without a signing key, since nothing fetched could be trusted.
async fn check_for_updates() -> laravel::Result<()> {
    if release::public_key().is_some() {
        release::refresh().await?;
    }
    Ok(())
}

pub fn create() -> Application {
    configure().create()
}
