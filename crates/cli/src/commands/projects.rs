use reqwest::Method;
use serde_json::{Value, json};

use super::{Session, confirm};
use crate::args::ProjectCommand;
use crate::client::{Client, Retry};
use crate::error::{Error, Exit, Result};
use crate::output::{self, column};

pub async fn run(session: &Session, command: ProjectCommand) -> Result<()> {
    let client = &session.client;
    match command {
        ProjectCommand::List => {
            let projects = client.list("/v1/projects", &[]).await?;
            output::list(
                session.json,
                projects,
                &[
                    column("ID", "/id"),
                    column("NAME", "/name"),
                    column("SLUG", "/slug"),
                    column("TAGS", "/tags"),
                ],
            );
        }
        ProjectCommand::Get { project } => {
            let id = resolve(client, &project).await?;
            let project = client.get(&format!("/v1/projects/{id}"), &[]).await?;
            output::item(session.json, &project);
        }
        ProjectCommand::Create {
            name,
            description,
            tags,
        } => {
            let body = json!({ "name": name, "description": description, "tag_names": tags });
            let project = client.post("/v1/projects", Some(&body), Retry::Never).await?;
            output::item(session.json, &project);
        }
        ProjectCommand::Delete {
            project,
            cascade,
            confirm: confirmation,
        } => {
            let services = if cascade { " and all its services" } else { "" };
            confirm(confirmation.yes, &format!("delete project `{project}`{services}"))?;
            let id = resolve(client, &project).await?;
            let query = [("cascade", cascade.to_string())];
            client
                .send(
                    Method::DELETE,
                    &format!("/v1/projects/{id}"),
                    &query,
                    None,
                    Retry::Never,
                )
                .await?;
            if session.json {
                output::json(&json!({ "deleted": true, "id": id }));
            } else {
                output::line(&format!("Deleted project {id}."));
            }
        }
    }
    Ok(())
}

/// The id of a project named by id, name or slug.
pub async fn resolve(client: &Client, reference: &str) -> Result<u64> {
    if let Ok(id) = reference.parse() {
        return Ok(id);
    }
    let projects = client.list("/v1/projects", &[]).await?;
    let matches = projects
        .iter()
        .filter(|project| project["name"].as_str() == Some(reference) || project["slug"].as_str() == Some(reference));
    only(matches, "project", reference)
}

/// The id of the one match; a name that fits several is never guessed at.
pub fn only<'a>(matches: impl Iterator<Item = &'a Value>, what: &str, reference: &str) -> Result<u64> {
    let ids: Vec<u64> = matches.filter_map(|item| item["id"].as_u64()).collect();
    match ids.as_slice() {
        [id] => Ok(*id),
        [] => Err(Error::new(Exit::NotFound, format!("No {what} `{reference}`."))),
        _ => Err(Error::new(
            Exit::Conflict,
            format!("Several {what}s are named `{reference}`; use an id: {ids:?}"),
        )),
    }
}
