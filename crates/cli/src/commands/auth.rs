use std::io::{BufRead, IsTerminal, Write};

use serde_json::{Value, json};

use super::Session;
use crate::args::ContextCommand;
use crate::client::Client;
use crate::config::{self, Config, Context, Credentials};
use crate::error::{Error, Exit, Result};
use crate::output::{self, column};

pub async fn login(
    as_json: bool,
    context: Option<&str>,
    url: Option<String>,
    token_stdin: bool,
    name: Option<String>,
) -> Result<()> {
    let mut config = Config::load()?;
    let named = name.or_else(|| context.map(str::to_string));
    let known = named
        .as_deref()
        .or(config.current.as_deref())
        .and_then(|name| config.contexts.get(name))
        .map(|context| context.url.clone());
    let url = match url.or_else(config::env_url).or(known) {
        Some(url) => url,
        None => prompt("Panel URL: ")?,
    };
    let url = config::normalize_url(&url)?;

    let token = read_token(&url, token_stdin)?;
    let me = Client::new(&url, Some(token.clone()))?.get("/v1/me", &[]).await?;

    let name = match named {
        Some(name) => name,
        None => default_name(&url),
    };
    let mut credentials = Credentials::load()?;
    credentials.tokens.insert(name.clone(), token);
    credentials.save()?;
    config.contexts.insert(name.clone(), Context { url: url.clone() });
    config.current = Some(name.clone());
    config.save()?;

    if as_json {
        output::json(&json!({ "context": name, "url": url, "user": me["user"], "workspace": me["workspace"] }));
    } else {
        output::line(&format!(
            "Logged in to {url} as {} (context `{name}`).",
            me["user"]["email"].as_str().unwrap_or("?")
        ));
    }
    Ok(())
}

fn read_token(url: &str, from_stdin: bool) -> Result<String> {
    let token = if from_stdin {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        line
    } else if let Some(token) = config::env_token() {
        token
    } else if std::io::stdin().is_terminal() {
        eprintln!("Create an API token at {url}/settings/api-tokens");
        rpassword::prompt_password("API token: ")?
    } else {
        return Err(Error::usage("Pass --token-stdin or set OPENOXIDE_TOKEN."));
    };
    match token.trim() {
        "" => Err(Error::usage("The token is empty.")),
        token => Ok(token.to_string()),
    }
}

fn prompt(question: &str) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::usage("Pass --url or set OPENOXIDE_URL."));
    }
    eprint!("{question}");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(answer)
}

fn default_name(url: &str) -> String {
    let parsed = url::Url::parse(url).ok();
    let host = parsed.as_ref().and_then(|url| url.host_str()).unwrap_or("default");
    match parsed.as_ref().and_then(url::Url::port) {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    }
}

pub fn logout(as_json: bool, context: Option<&str>) -> Result<()> {
    let config = Config::load()?;
    let Some((name, _)) = config.selected(context)? else {
        return Err(Error::new(Exit::Auth, "Not logged in."));
    };
    let mut credentials = Credentials::load()?;
    credentials.tokens.remove(name);
    credentials.save()?;

    if as_json {
        output::json(&json!({ "context": name, "logged_out": true }));
    } else {
        output::line(&format!(
            "Logged out of `{name}`. The token itself stays valid until you revoke it."
        ));
    }
    Ok(())
}

pub fn context(as_json: bool, command: ContextCommand) -> Result<()> {
    let mut config = Config::load()?;
    match command {
        ContextCommand::List => {
            let credentials = Credentials::load()?;
            let rows = config
                .contexts
                .iter()
                .map(|(name, context)| {
                    json!({
                        "name": name,
                        "url": context.url,
                        "current": config.current.as_deref() == Some(name),
                        "logged_in": credentials.tokens.contains_key(name),
                    })
                })
                .collect();
            output::list(
                as_json,
                rows,
                &[
                    column("NAME", "/name"),
                    column("URL", "/url"),
                    column("CURRENT", "/current"),
                    column("LOGGED IN", "/logged_in"),
                ],
            );
        }
        ContextCommand::Use { name } => {
            config.selected(Some(&name))?;
            config.current = Some(name.clone());
            config.save()?;
            if as_json {
                output::json(&json!({ "current": name }));
            } else {
                output::line(&format!("Now using `{name}`."));
            }
        }
    }
    Ok(())
}

pub async fn whoami(session: &Session) -> Result<()> {
    let me = session.client.get("/v1/me", &[]).await?;
    if session.json {
        output::json(&me);
    } else {
        describe(&me);
    }
    Ok(())
}

pub async fn status(as_json: bool, context: Option<&str>) -> Result<()> {
    let target = Config::load()?.target(context)?;
    let client = Client::new(&target.url, target.token.clone())?;
    let version = client.get("/v1/version", &[]).await?;
    let me = match target.token {
        Some(_) => Some(client.get("/v1/me", &[]).await?),
        None => None,
    };

    if as_json {
        output::json(&json!({
            "context": target.context,
            "url": target.url,
            "panel": version,
            "me": me,
        }));
        return Ok(());
    }
    output::line(&format!("Panel:     {}", target.url));
    output::line(&format!("Version:   {}", version["version"].as_str().unwrap_or("?")));
    match me {
        Some(me) => describe(&me),
        None => output::line("Not logged in."),
    }
    Ok(())
}

fn describe(me: &Value) {
    let text = |pointer: &str| me.pointer(pointer).and_then(Value::as_str).unwrap_or("?").to_string();
    let scopes: Vec<_> = me["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    output::line(&format!("User:      {} <{}>", text("/user/name"), text("/user/email")));
    output::line(&format!("Workspace: {}", text("/workspace/name")));
    output::line(&format!("Scopes:    {}", scopes.join(", ")));
    if let Some(expires) = me["expires_at"].as_str() {
        output::line(&format!("Expires:   {expires}"));
    }
}
