//! Follows a service's container output on its host and tells the page when there is more.

use std::time::Duration;

use futures_util::future::join_all;
use laravel::auth::Authenticated;
use laravel::http::sse::EventStream;
use laravel::prelude::*;
use os::docker::{DockerCli, DockerStreamEvent};
use tokio::sync::mpsc;

use super::services::{LogTarget, load_authorized_service, log_target};
use crate::actions::services::CONTAINER_TIMEOUT;
use crate::http::dto::services::ContainerLogsQuery;
use crate::http::handlers::follow_stream::{FOLLOW, follow_stream};
use crate::models::{Service, ServicePolicy, User};

/// Output written within this long is announced once.
const GAP: Duration = Duration::from_secs(2);

/// `grown` when there is more to read, and `ended` when nothing is left to follow, such as after
/// the container stopped.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerLogsQuery>,
) -> laravel::Result<EventStream> {
    let (service, executor) = load_authorized_service(&user, service.id, ServicePolicy::view).await?;
    let target = log_target(&service, &executor.docker(CONTAINER_TIMEOUT), &query).await?;

    Ok(follow_stream(executor, GAP, async move |host, output| {
        follow(&host.docker(FOLLOW), target, output).await;
    }))
}

/// Starts at the last line, so output written while this was starting is announced too.
async fn follow(docker: &DockerCli, target: LogTarget, output: mpsc::Sender<DockerStreamEvent>) {
    let ended = match target {
        LogTarget::SwarmApp(name) => vec![docker.services().logs(name).follow().tail("1").stream(output).await],
        LogTarget::SwarmServices(names) => {
            join_all(
                names
                    .into_iter()
                    .map(|name| docker.services().logs(name).follow().tail("1").stream(output.clone())),
            )
            .await
        }
        LogTarget::Container(name) => vec![docker.container(name).logs().follow().tail(1).stream(output).await],
        LogTarget::Project(stack) => {
            let compose = docker.compose();
            let logs = compose.logs_all().project(stack.project).file(stack.file);
            let logs = logs.env_file(stack.env_path).no_color().follow().tail(1);
            vec![logs.stream(output).await]
        }
    };
    for error in ended.into_iter().filter_map(Result::err) {
        tracing::debug!(%error, "a followed log ended");
    }
}
