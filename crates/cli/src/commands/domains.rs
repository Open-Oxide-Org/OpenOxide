use reqwest::Method;
use serde_json::{Map, Value, json};

use super::{Session, confirm, services};
use crate::args::DomainCommand;
use crate::client::Retry;
use crate::error::Result;
use crate::output::{self, column};

pub async fn run(session: &Session, command: DomainCommand) -> Result<()> {
    let client = &session.client;
    match command {
        DomainCommand::List { service } => {
            let id = services::resolve(client, &service).await?;
            let domains = client.list(&format!("/v1/services/{id}/domains"), &[]).await?;
            output::list(
                session.json,
                domains,
                &[
                    column("ID", "/id"),
                    column("HOST", "/host"),
                    column("PATH", "/path"),
                    column("PORT", "/port"),
                    column("HTTPS", "/https"),
                    column("CERTIFICATE", "/certificate_type"),
                ],
            );
        }
        DomainCommand::Add {
            service,
            host,
            path,
            port,
            https,
            certificate,
            strip_path,
        } => {
            let id = services::resolve(client, &service).await?;
            let fields = [
                ("host", json!(host)),
                ("path", json!(path)),
                ("port", json!(port)),
                ("https", json!(https)),
                (
                    "certificate_type",
                    json!(certificate.map(|certificate| certificate.name())),
                ),
                ("strip_path", json!(strip_path)),
            ];
            let body: Map<String, Value> = fields
                .into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key.to_string(), value))
                .collect();
            let domain = client
                .post(&format!("/v1/services/{id}/domains"), Some(&body.into()), Retry::Never)
                .await?;
            output::item(session.json, &domain);
        }
        DomainCommand::Remove {
            id,
            confirm: confirmation,
        } => {
            confirm(confirmation.yes, &format!("remove domain {id}"))?;
            client
                .send(Method::DELETE, &format!("/v1/domains/{id}"), &[], None, Retry::Never)
                .await?;
            if session.json {
                output::json(&json!({ "deleted": true, "id": id }));
            } else {
                output::line(&format!("Removed domain {id}."));
            }
        }
    }
    Ok(())
}
