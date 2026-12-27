use std::time::Duration;

use serde_json::{Value, json};

use super::{Session, services};
use crate::args::{DeploymentCommand, WaitArgs};
use crate::client::Retry;
use crate::error::{Error, Exit, Result};
use crate::output::{self, column};

pub async fn deploy(session: &Session, service: &str, request_id: Option<String>, wait: &WaitArgs) -> Result<()> {
    if request_id.as_deref().is_some_and(|id| id.is_empty() || id.len() > 64) {
        return Err(Error::usage("A request id has 1 to 64 characters."));
    }
    let id = services::resolve(&session.client, service).await?;
    // One id for every attempt, so a retry after a lost answer finds the deployment it created.
    let request_id = request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let body = json!({ "request_id": request_id });
    let deployment = session
        .client
        .post(&format!("/v1/services/{id}/deployments"), Some(&body), Retry::Safe)
        .await?;
    finish(session, deployment, wait).await
}

pub async fn run(session: &Session, command: DeploymentCommand) -> Result<()> {
    let client = &session.client;
    match command {
        DeploymentCommand::List { service, status } => {
            let mut query = Vec::new();
            if let Some(service) = service {
                query.push(("service_id", services::resolve(client, &service).await?.to_string()));
            }
            query.extend(status.map(|status| ("status", status.name().to_string())));
            let deployments = client.list("/v1/deployments", &query).await?;
            output::list(
                session.json,
                deployments,
                &[
                    column("ID", "/id"),
                    column("SERVICE", "/service_id"),
                    column("STATUS", "/status"),
                    column("STARTED", "/started_at"),
                    column("FINISHED", "/finished_at"),
                ],
            );
        }
        DeploymentCommand::Get { id } => {
            let deployment = client.get(&format!("/v1/deployments/{id}"), &[]).await?;
            output::item(session.json, &deployment);
        }
        DeploymentCommand::Cancel { id } => {
            let deployment = client
                .post(&format!("/v1/deployments/{id}/cancel"), None, Retry::Never)
                .await?;
            output::item(session.json, &deployment);
        }
        DeploymentCommand::Rollback { id, wait } => {
            let deployment = client
                .post(&format!("/v1/deployments/{id}/rollback"), None, Retry::Never)
                .await?;
            finish(session, deployment, &wait).await?;
        }
    }
    Ok(())
}

/// Prints the deployment, after following it to its end with `--wait`.
async fn finish(session: &Session, deployment: Value, wait: &WaitArgs) -> Result<()> {
    if !wait.wait {
        output::item(session.json, &deployment);
        return Ok(());
    }
    let Some(id) = deployment["id"].as_u64() else {
        return Err(Error::general("The panel did not say which deployment it queued."));
    };
    eprintln!("Waiting for deployment {id}...");
    let finished = match tokio::time::timeout(wait.timeout, follow(session, id)).await {
        Ok(finished) => finished?,
        Err(_) => {
            // Scripts still learn which deployment to look at.
            output::item(session.json, &deployment);
            return Err(Error::new(
                Exit::Timeout,
                format!("Deployment {id} is still going. Follow it with `openoxide logs --deployment {id} -f`."),
            ));
        }
    };
    output::item(session.json, &finished);

    match finished["status"].as_str() {
        Some("succeeded") => Ok(()),
        status => Err(Error::new(
            Exit::DeployFailed,
            format!("Deployment {id} {}.", status.unwrap_or("did not succeed")),
        )),
    }
}

/// Polls until the deployment is done, copying its build log to stderr when the token may read it.
async fn follow(session: &Session, id: u64) -> Result<Value> {
    let mut logs = Some(0);
    loop {
        // Read the status first, so the log fetched after a finished one is complete.
        let deployment = session.client.get(&format!("/v1/deployments/{id}"), &[]).await;
        if let Some(from) = logs {
            let query = [("from", u64::to_string(&from))];
            match session.client.get(&format!("/v1/deployments/{id}/logs"), &query).await {
                Ok(chunk) => {
                    eprint!("{}", chunk["text"].as_str().unwrap_or_default());
                    logs = Some(chunk["offset"].as_u64().unwrap_or(from));
                }
                Err(error) if error.exit == Exit::Auth => logs = None,
                // The status poll is what decides; a missed chunk is fetched next time.
                Err(_) => {}
            }
        }
        match deployment {
            Ok(deployment) if deployment["done"].as_bool() == Some(true) => {
                // The summary printed to stdout leaves the log to `deployments get`.
                let mut deployment = deployment;
                if let Some(object) = deployment.as_object_mut() {
                    object.remove("logs");
                }
                return Ok(deployment);
            }
            Ok(_) => {}
            // A panel restarting mid-deploy is waited out; the timeout bounds it.
            Err(error) if error.exit == Exit::General => eprintln!("{}", error.message),
            Err(error) => return Err(error),
        }
        tokio::time::sleep(poll_interval()).await;
    }
}

pub fn poll_interval() -> Duration {
    let milliseconds = std::env::var("OPENOXIDE_POLL_MS")
        .ok()
        .and_then(|value| value.parse().ok());
    Duration::from_millis(milliseconds.unwrap_or(2000).max(10))
}
