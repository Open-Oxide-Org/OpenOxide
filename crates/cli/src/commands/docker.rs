use serde_json::Value;

use super::{Session, servers};
use crate::args::DockerCommand;
use crate::error::{Error, Result};
use crate::output::{self, Column, column};

const CONTAINERS: &[Column] = &[
    column("ID", "/id"),
    column("NAME", "/name"),
    column("STATE", "/state"),
    column("HEALTH", "/health"),
    column("IMAGE", "/image"),
    column("PORTS", "/ports"),
];
const IMAGES: &[Column] = &[
    column("ID", "/id"),
    column("TAGS", "/tags"),
    column("BYTES", "/size"),
    column("CREATED", "/created_at"),
];
const VOLUMES: &[Column] = &[
    column("NAME", "/name"),
    column("DRIVER", "/driver"),
    column("BYTES", "/size"),
    column("MOUNTPOINT", "/mountpoint"),
];
const NETWORKS: &[Column] = &[
    column("ID", "/id"),
    column("NAME", "/name"),
    column("DRIVER", "/driver"),
    column("SCOPE", "/scope"),
    column("SUBNETS", "/subnets"),
];

pub async fn run(session: &Session, command: DockerCommand) -> Result<()> {
    let (on, kind, columns) = match command {
        DockerCommand::Ps(on) => (on, "containers", CONTAINERS),
        DockerCommand::Images(on) => (on, "images", IMAGES),
        DockerCommand::Volumes(on) => (on, "volumes", VOLUMES),
        DockerCommand::Networks(on) => (on, "networks", NETWORKS),
    };
    let id = servers::resolve(&session.client, &on.server).await?;
    let mut answer = session
        .client
        .get(&format!("/v1/servers/{id}/docker/{kind}"), &[])
        .await?;
    // A host that cannot be read is a 200 that says why.
    if answer["state"].as_str() == Some("unavailable") {
        let reason = answer["reason"].as_str().unwrap_or("Docker cannot be read.");
        return Err(Error::general(reason));
    }
    let Some(Value::Array(mut items)) = answer.pointer_mut("/report/items").map(Value::take) else {
        return Err(Error::general("The panel answered with something that is not a list."));
    };
    if !session.json {
        for item in &mut items {
            shorten(&mut item["id"]);
        }
    }
    output::list(session.json, items, columns);
    Ok(())
}

/// Docker's usual 12 characters; `--json` keeps the whole id.
fn shorten(id: &mut Value) {
    if let Some(text) = id.as_str() {
        let short: String = text.trim_start_matches("sha256:").chars().take(12).collect();
        *id = short.into();
    }
}
