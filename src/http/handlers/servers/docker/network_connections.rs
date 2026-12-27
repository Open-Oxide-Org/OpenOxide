use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::{administered, audited};
use crate::http::dto::docker::{ConnectContainer, DockerChanged, docker_error};
use crate::models::User;
use crate::services::server::docker::{DockerObjectId, networks};

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, network)): Path<(u64, String)>,
    Valid(form): Valid<ConnectContainer>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let network = DockerObjectId::parse(&network).map_err(docker_error)?;
    let container = DockerObjectId::parse(&form.container).map_err(docker_error)?;
    let host = server.clone();
    audited(user, server, "server.docker_network_connected", async move {
        let connected = networks::connect(&host, &network, &container).await;
        let subject = format!("{container} on {network}");
        (subject, connected.map(|()| "Connected the container.".to_string()))
    })
    .await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, network, container)): Path<(u64, String, String)>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let network = DockerObjectId::parse(&network).map_err(docker_error)?;
    let container = DockerObjectId::parse(&container).map_err(docker_error)?;
    let host = server.clone();
    audited(user, server, "server.docker_network_disconnected", async move {
        let disconnected = networks::disconnect(&host, &network, &container).await;
        let subject = format!("{container} on {network}");
        (
            subject,
            disconnected.map(|()| "Disconnected the container.".to_string()),
        )
    })
    .await
}
