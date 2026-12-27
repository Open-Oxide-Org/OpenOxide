use laravel::model::update;
use laravel::queue::{Queueable, job};

use crate::models::{Certificate, InAppNotification, NotificationLevel, Server};
use crate::services::domains::certificates::{install, remove};

/// Brings the server in line with a certificate's chosen server.
#[derive(Queueable)]
pub struct InstallCertificate {
    pub certificate_id: u64,
}

#[job(timeout = 5.minutes())]
impl InstallCertificate {
    pub async fn handle(self) -> laravel::Result<()> {
        let Some(mut certificate) = Certificate::find(self.certificate_id).await? else {
            return Ok(());
        };
        if let Some(previous) = certificate.installed_server_id
            && Some(previous) != certificate.server_id
        {
            RemoveCertificate {
                certificate_id: certificate.id,
                server_id: previous,
            }
            .dispatch()
            .await?;
            update!(certificate {
                installed_server_id: None::<u64>,
                installed_at: None::<laravel::time::Timestamp>,
            })
            .await?;
        }
        let Some(server_id) = certificate.server_id else {
            update!(certificate {
                install_status: None::<String>,
                install_error: None::<String>,
            })
            .await?;
            return Ok(());
        };

        let result = match target_server(server_id, &certificate).await? {
            Some(server) => install(&server, &certificate).await,
            None => Err("The target server no longer exists.".to_string()),
        };
        match result {
            Ok(()) => {
                update!(certificate {
                    install_status: Some("installed"),
                    install_error: None::<String>,
                    installed_at: Some(laravel::now()),
                    installed_server_id: Some(server_id),
                })
                .await?;
            }
            Err(error) => fail(certificate, &error).await?,
        }

        Ok(())
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        if let Some(certificate) = Certificate::find(self.certificate_id).await? {
            fail(certificate, &error.to_string()).await?;
        }

        Ok(())
    }
}

async fn fail(mut certificate: Certificate, error: &str) -> laravel::Result<()> {
    let error: String = error.chars().take(500).collect();
    update!(certificate {
        install_status: Some("failed"),
        install_error: Some(error.as_str()),
    })
    .await?;
    let title = format!("Certificate {} was not installed", certificate.name);
    InAppNotification::push(
        certificate.user_id,
        certificate.workspace_id,
        NotificationLevel::Error,
        &title,
        &error,
        Some("/certificates"),
    )
    .await;
    crate::actions::certificates::notify_certificate(certificate.user_id, &title, &error).await;

    Ok(())
}

/// The chosen server, while it is still the certificate owner's or in its workspace.
async fn target_server(server_id: u64, certificate: &Certificate) -> laravel::Result<Option<Server>> {
    let shared = |server: &Server| {
        server.user_id == certificate.user_id
            || (certificate.workspace_id.is_some() && server.workspace_id == certificate.workspace_id)
    };
    Ok(Server::find(server_id).await?.filter(shared))
}

/// Takes a deleted or moved certificate's files off a server.
#[derive(Queueable)]
pub struct RemoveCertificate {
    pub certificate_id: u64,
    pub server_id: u64,
}

#[job(timeout = 5.minutes())]
impl RemoveCertificate {
    pub async fn handle(self) -> laravel::Result<()> {
        let Some(server) = Server::find(self.server_id).await? else {
            return Ok(());
        };
        remove(&server, self.certificate_id).await.map_err(laravel::Error::msg)
    }
}
