use std::net::SocketAddr;

use push_relay::{config, router};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let relay = config::relay_from_env();
    let listener = tokio::net::TcpListener::bind(config::listen_address()).await?;
    println!(
        "push-relay listening on {} (fcm: {}, apns: {}, auth: {})",
        listener.local_addr()?,
        relay.fcm.is_some(),
        relay.apns.is_some(),
        relay.auth_token.is_some(),
    );

    axum::serve(
        listener,
        router(relay).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await
}

/// `docker stop` sends SIGTERM, which a container's first process ignores unless it listens.
async fn shutdown() {
    use tokio::signal::unix::{SignalKind, signal};

    let Ok(mut terminate) = signal(SignalKind::terminate()) else {
        return;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
