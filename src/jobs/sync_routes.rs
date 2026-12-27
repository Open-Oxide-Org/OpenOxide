use laravel::queue::{Queueable, job};

use crate::models::{Server, Service};
use crate::services::server::executor::ServerExecutor;
use crate::services::{routing, swarm};

/// Brings one server in line with a service: its routes when the service sits there, none once the
/// service has moved away or was deleted.
#[derive(Queueable)]
pub struct SyncRoutes {
    pub service_id: u64,
    pub server_id: u64,
}

#[job(timeout = 5.minutes())]
impl SyncRoutes {
    pub async fn handle(self) -> laravel::Result<()> {
        let Some(server) = Server::find(self.server_id).await? else {
            return Ok(());
        };
        let service = Service::find(self.service_id).await?;
        // An unreachable server is not worth failing the request over: the next deploy syncs again.
        match self.sync(&server, service.as_ref()).await {
            Ok(notes) => notes
                .iter()
                .for_each(|note| tracing::info!(service = self.service_id, "{note}")),
            Err(error) => tracing::warn!(service = self.service_id, %error, "domain routing was not updated"),
        }

        Ok(())
    }

    async fn sync(&self, server: &Server, service: Option<&Service>) -> Result<Vec<String>, String> {
        let current = service.and_then(|service| service.server_id);
        let ingress = ServerExecutor::new(server)?;
        // The manager is read for stack services, and may hold a route file it should no longer have.
        let mut unreachable = None;
        let manager = match server.swarm_role {
            Some(_) => match swarm::resolve(server).await {
                Ok(route) if route.control.id != server.id => {
                    Some((route.control.id, ServerExecutor::new(&route.control)?))
                }
                Ok(_) => None,
                Err(error) => {
                    unreachable = Some(format!("The manager's route file was not checked: {error}"));
                    None
                }
            },
            None => None,
        };

        let synced = match service.filter(|_| current == Some(server.id)) {
            Some(service) => {
                let control = manager.as_ref().map_or(&ingress, |(_, executor)| executor);
                routing::sync(service, &ingress, control).await
            }
            None => routing::remove(self.service_id, &ingress).await.map(|()| Vec::new()),
        };
        // A manager that is the service's new server keeps its file: it may be what serves the domain.
        if let Some((id, executor)) = &manager
            && current != Some(*id)
            // A failed write leaves the manager's copy as the only one still routing.
            && (synced.is_ok() || current != Some(server.id))
        {
            routing::remove(self.service_id, executor).await?;
        }
        let mut notes = synced?;
        notes.extend(unreachable);
        Ok(notes)
    }
}
