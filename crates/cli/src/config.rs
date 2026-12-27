//! Saved contexts in `config.toml`, their tokens in `credentials.toml`, readable by the owner only.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Exit, Result};

const URL_VARIABLE: &str = "OPENOXIDE_URL";
const TOKEN_VARIABLE: &str = "OPENOXIDE_TOKEN";

#[derive(Default, Serialize, Deserialize)]
pub struct Config {
    pub current: Option<String>,
    #[serde(default)]
    pub contexts: BTreeMap<String, Context>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Context {
    pub url: String,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Credentials {
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
}

/// The panel this run talks to.
pub struct Target {
    pub context: Option<String>,
    pub url: String,
    pub token: Option<String>,
}

pub fn env_url() -> Option<String> {
    filled(URL_VARIABLE)
}

pub fn env_token() -> Option<String> {
    filled(TOKEN_VARIABLE)
}

fn filled(variable: &str) -> Option<String> {
    std::env::var(variable).ok().filter(|value| !value.trim().is_empty())
}

fn directory() -> Result<PathBuf> {
    if let Some(path) = filled("OPENOXIDE_CONFIG_DIR") {
        return Ok(path.into());
    }
    if let Some(path) = filled("XDG_CONFIG_HOME") {
        return Ok(Path::new(&path).join("openoxide"));
    }
    match filled("HOME") {
        Some(home) => Ok(Path::new(&home).join(".config/openoxide")),
        None => Err(Error::general("Set HOME or OPENOXIDE_CONFIG_DIR.")),
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        read("config.toml")
    }

    pub fn save(&self) -> Result<()> {
        write("config.toml", self)
    }

    /// The context `--context` names, else the current one.
    pub fn selected(&self, requested: Option<&str>) -> Result<Option<(&str, &Context)>> {
        let Some(name) = requested.or(self.current.as_deref()) else {
            return Ok(None);
        };
        match self.contexts.get_key_value(name) {
            Some((name, context)) => Ok(Some((name, context))),
            None => Err(Error::usage(format!(
                "There is no context `{name}`; see `openoxide context list`."
            ))),
        }
    }

    pub fn target(&self, requested: Option<&str>) -> Result<Target> {
        let selected = self.selected(requested)?;
        let url = env_url().or_else(|| selected.map(|(_, context)| context.url.clone()));
        let Some(url) = url else {
            return Err(Error::new(
                Exit::Auth,
                "Not logged in. Run `openoxide login`, or set OPENOXIDE_URL and OPENOXIDE_TOKEN.",
            ));
        };
        let url = normalize_url(&url)?;
        let token = match env_token() {
            Some(token) => Some(token.trim().to_string()),
            // A saved token only ever goes to the panel it was saved for.
            None => match selected.filter(|(_, context)| context.url == url) {
                Some((name, _)) => Credentials::load()?.tokens.remove(name),
                None => None,
            },
        };

        Ok(Target {
            context: selected.map(|(name, _)| name.to_string()),
            url,
            token,
        })
    }
}

impl Credentials {
    pub fn load() -> Result<Self> {
        read("credentials.toml")
    }

    pub fn save(&self) -> Result<()> {
        write("credentials.toml", self)
    }
}

pub fn normalize_url(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/');
    let parsed =
        url::Url::parse(url).map_err(|_| Error::usage("The panel URL must look like https://panel.example."))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(Error::usage("The panel URL must look like https://panel.example."));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(Error::usage("The panel URL must not carry a user name or password."));
    }
    Ok(url.to_string())
}

fn read<T: DeserializeOwned + Default>(file: &str) -> Result<T> {
    // CI that passes everything in the environment may have no home directory.
    let Ok(directory) = directory() else {
        return Ok(T::default());
    };
    let path = directory.join(file);
    match std::fs::read_to_string(&path) {
        // The parser's message can quote a line of the file, which may hold a token.
        Ok(text) => toml::from_str(&text).map_err(|_| Error::general(format!("{} is not valid.", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(Error::general(format!("Cannot read {}: {error}", path.display()))),
    }
}

fn write<T: Serialize>(file: &str, value: &T) -> Result<()> {
    let text = toml::to_string_pretty(value).map_err(|error| Error::general(error.to_string()))?;
    write_private(&directory()?.join(file), &text)
}

/// Replaces `path` with a file only its owner can read, never leaving it half written.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty());
    let parent = parent.unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4()));

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    let written = options
        .open(&temporary)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written.map_err(|error| Error::general(format!("Cannot write {}: {error}", path.display())))
}
