//! Reading a service's repository on the host that builds it. Callers authorize the service first.

use laravel::validation::invalid;
use os::exec::CommandExecutor;
use os::git::handles::TreeListing;

use crate::http::dto::services::{SourceFileEntry, SourceFileView, SourceFiles};
use crate::jobs::deploy_service::cluster_route;
use crate::models::{Server, Service, ServiceKind};
use crate::services::deploy::source_files::{self, SourceError};
use crate::services::deploy::{PatchPath, checkout_dir};
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm::PlacementTarget;

const NOT_DEPLOYED: &str = "Deploy once to browse repository files.";
const NO_SHELL: &str = "Browsing needs a reachable server that allows shells (OPENOXIDE_ALLOW_SHELL=1 on \
                        agent hosts) or uses SSH. You can still type a path.";
const UNREADABLE: &str = "The repository files could not be read. You can still type a path.";

/// The checkout and the way to it: apps are built where their tasks are placed, everything else on
/// the service's server or its cluster's manager. `Err` is the reason there is nothing to read.
async fn checkout(service: &Service) -> laravel::Result<Result<(CommandExecutor, String), &'static str>> {
    if !service.takes_patches() {
        return Ok(Err("Only services that build from a Git repository have files here."));
    }
    let Ok(dir) = checkout_dir(service) else {
        return Ok(Err(UNREADABLE));
    };
    let Some(server_id) = service.server_id else {
        return Ok(Err(NOT_DEPLOYED));
    };
    let mut host = Server::query().find_or_fail(server_id).await?;
    if service.runs_on_cluster() {
        let route = match cluster_route(service, &host).await {
            Ok(route) => route,
            Err(error) => {
                tracing::warn!(service = service.id, %error, "No build node for the repository browser");
                return Ok(Err(UNREADABLE));
            }
        };
        host = match route.target {
            PlacementTarget::Node { server, .. } if service.kind == ServiceKind::App => server,
            _ => route.control,
        };
    }
    let executor = match ServerExecutor::new(&host) {
        Ok(executor) => executor.direct_script_executor().await,
        Err(error) => Err(error),
    };
    Ok(match executor {
        Ok(executor) => Ok((executor, dir)),
        Err(error) => {
            tracing::warn!(service = service.id, %error, "No shell for the repository browser");
            Err(NO_SHELL)
        }
    })
}

fn reason(service: &Service, error: SourceError) -> &'static str {
    match error {
        SourceError::NotCheckedOut => NOT_DEPLOYED,
        SourceError::Refused(why) => why,
        SourceError::Failed(error) => {
            tracing::warn!(service = service.id, %error, "Reading the repository failed");
            UNREADABLE
        }
    }
}

pub async fn list(service: &Service) -> laravel::Result<SourceFiles> {
    let unavailable = |why: &str| SourceFiles {
        unavailable: Some(why.to_string()),
        ..SourceFiles::default()
    };
    let (executor, dir) = match checkout(service).await? {
        Ok(checkout) => checkout,
        Err(why) => return Ok(unavailable(why)),
    };
    Ok(match source_files::list(&executor, &dir).await {
        Ok(TreeListing { entries, truncated }) => SourceFiles {
            files: entries
                .into_iter()
                .map(|entry| SourceFileEntry {
                    path: entry.path,
                    blob: entry.blob,
                    size: entry.size,
                })
                .collect(),
            truncated,
            unavailable: None,
        },
        Err(error) => unavailable(reason(service, error)),
    })
}

pub async fn read(service: &Service, file_path: &str) -> laravel::Result<SourceFileView> {
    let path = match PatchPath::parse(file_path) {
        Ok(path) => path,
        Err(error) => invalid!(file_path => error),
    };
    let (executor, dir) = match checkout(service).await? {
        Ok(checkout) => checkout,
        Err(why) => invalid!(file_path => why),
    };
    let file = match source_files::read(&executor, &dir, &path).await {
        Ok(file) => file,
        Err(error) => invalid!(file_path => reason(service, error)),
    };
    Ok(SourceFileView {
        path: path.as_str().to_string(),
        blob: file.blob,
        size: file.size,
        content: file.content,
    })
}
