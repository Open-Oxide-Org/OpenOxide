use std::collections::BTreeMap;

use reqwest::Method;
use serde_json::{Value, json};

use super::{Session, confirm, services};
use crate::args::EnvCommand;
use crate::client::Retry;
use crate::config::write_private;
use crate::dotenv;
use crate::error::{Error, Exit, Result};
use crate::output;

pub async fn run(session: &Session, command: EnvCommand) -> Result<()> {
    match command {
        EnvCommand::List { service } => {
            let answer = read(session, &service).await?;
            if session.json {
                output::json(&answer["keys"]);
            } else {
                print_keys(&answer);
            }
        }
        EnvCommand::Get { service, key } => {
            let mut variables = values(&read(session, &service).await?)?;
            if let Some(key) = key {
                let Some(value) = variables.remove(&key) else {
                    return Err(Error::new(Exit::NotFound, format!("No variable `{key}`.")));
                };
                if session.json {
                    output::json(&json!({ key: value }));
                } else {
                    output::line(&value);
                }
            } else if session.json {
                output::json(&json!(variables));
            } else {
                output::text(&dotenv::render(&variables));
            }
        }
        EnvCommand::Set { service, pairs } => {
            let mut changes = BTreeMap::new();
            for pair in pairs {
                let Some((key, value)) = pair.split_once('=').filter(|(key, _)| dotenv::is_name(key)) else {
                    // The argument may be a secret typed without its name, so it is not echoed.
                    return Err(Error::usage("Every argument must be KEY=VALUE."));
                };
                changes.insert(key.to_string(), Some(value.to_string()));
            }
            write(session, &service, Method::PATCH, json!({ "variables": changes })).await?;
        }
        EnvCommand::Unset { service, keys } => {
            if keys.iter().any(|key| !dotenv::is_name(key)) {
                return Err(Error::usage("Pass variable names only."));
            }
            let changes: BTreeMap<_, Option<String>> = keys.into_iter().map(|key| (key, None)).collect();
            write(session, &service, Method::PATCH, json!({ "variables": changes })).await?;
        }
        EnvCommand::Pull {
            service,
            file,
            confirm: overwrite,
        } => {
            let variables = values(&read(session, &service).await?)?;
            let text = dotenv::render(&variables);
            match file {
                Some(path) => {
                    if path.exists() {
                        confirm(overwrite.yes, &format!("overwrite {}", path.display()))?;
                    }
                    write_private(&path, &text)?;
                    eprintln!("Wrote {} variables to {}.", variables.len(), path.display());
                    if session.json {
                        output::json(&json!({ "file": path, "keys": variables.keys().collect::<Vec<_>>() }));
                    }
                }
                None if session.json => output::json(&json!(variables)),
                None => output::text(&text),
            }
        }
        EnvCommand::Push {
            service,
            file,
            replace,
            confirm: confirmation,
        } => {
            let text = std::fs::read_to_string(&file)
                .map_err(|error| Error::usage(format!("Cannot read {}: {error}", file.display())))?;
            let variables = dotenv::parse(&text)?;
            let method = if replace {
                confirm(
                    confirmation.yes,
                    &format!("remove the variables of `{service}` that are not in {}", file.display()),
                )?;
                Method::PUT
            } else {
                Method::PATCH
            };
            write(session, &service, method, json!({ "variables": variables })).await?;
        }
    }
    Ok(())
}

async fn read(session: &Session, service: &str) -> Result<Value> {
    let id = services::resolve(&session.client, service).await?;
    session.client.get(&format!("/v1/services/{id}/variables"), &[]).await
}

/// Setting the same values twice is harmless, so writes are retried.
async fn write(session: &Session, service: &str, method: Method, body: Value) -> Result<()> {
    let id = services::resolve(&session.client, service).await?;
    let path = format!("/v1/services/{id}/variables");
    let answer = session
        .client
        .send(method, &path, &[], Some(&body), Retry::Safe)
        .await?;
    if session.json {
        // Only the names: a write never echoes values back into CI logs.
        output::json(&json!({ "keys": answer["keys"] }));
    } else {
        print_keys(&answer);
    }
    eprintln!("Saved. Deploy the service to apply it.");
    Ok(())
}

fn print_keys(answer: &Value) {
    for key in answer["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        output::line(key);
    }
}

fn values(answer: &Value) -> Result<BTreeMap<String, String>> {
    let Some(variables) = answer["variables"].as_object() else {
        return Err(Error::new(
            Exit::Auth,
            "Reading values needs a token with the `secrets` scope.",
        ));
    };
    Ok(variables
        .iter()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
        .collect())
}
