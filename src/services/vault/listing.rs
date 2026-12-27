//! Secret names for the pickers. Values are never copied out of a provider's response.

use laravel::http::client;
use serde::Serialize;
use serde_json::{Value, json};

use super::{Connection, PREFIX, Store, VaultKind, get};

pub const UNSUPPORTED_MESSAGE: &str = "This provider does not support listing keys; enter the secret name manually";

/// Names returned at most, so a huge store cannot flood the page.
const LIMIT: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    /// Can be referenced as it is.
    Key,
    /// HashiCorp: a path holding more paths.
    Folder,
    /// HashiCorp: a secret whose fields are the referenceable keys.
    Secret,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    /// The text `resolve_references` reads this key with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Listing {
    Listed { entries: Vec<Entry>, truncated: bool },
    Unsupported { message: String },
    Failed { message: String },
}

/// Where to look: a folder for HashiCorp and Infisical, and a HashiCorp secret to read fields of.
#[derive(Debug, Default, Clone, Copy)]
pub struct Location<'a> {
    pub path: Option<&'a str>,
    pub secret: Option<&'a str>,
}

enum ListError {
    Unsupported,
    Failed(String),
}

impl From<String> for ListError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Names gathered from a provider and whether it had more than were read.
#[derive(Default)]
struct Found {
    /// Name, kind and, for a key, the part of the reference after the provider's name.
    names: Vec<(String, EntryKind, Option<String>)>,
    truncated: bool,
}

impl Found {
    fn key(&mut self, name: impl Into<String>, secret: impl Into<String>) {
        self.names.push((name.into(), EntryKind::Key, Some(secret.into())));
    }

    fn full(&self) -> bool {
        self.names.len() >= LIMIT
    }
}

pub async fn list_keys(provider_name: &str, connection: &Connection<'_>, location: Location<'_>) -> Listing {
    if VaultKind::lenient(connection.provider_type).is_none() {
        return Listing::Unsupported {
            message: UNSUPPORTED_MESSAGE.to_string(),
        };
    }
    let mut store = match Store::new(provider_name, connection) {
        Ok(store) => store,
        Err(message) => return Listing::Failed { message },
    };
    match store.list(location).await {
        Ok(found) => listed(provider_name, found),
        Err(ListError::Unsupported) => Listing::Unsupported {
            message: UNSUPPORTED_MESSAGE.to_string(),
        },
        Err(ListError::Failed(message)) => Listing::Failed { message },
    }
}

fn listed(provider_name: &str, mut found: Found) -> Listing {
    found.names.sort_by(|a, b| a.0.cmp(&b.0));
    found.names.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
    let truncated = found.truncated || found.names.len() > LIMIT;
    let entries = found
        .names
        .into_iter()
        .filter(|(_, _, secret)| secret.as_deref().is_none_or(referenceable))
        .take(LIMIT)
        .map(|(name, kind, secret)| Entry {
            name,
            kind,
            reference: secret.map(|secret| format!("{PREFIX}{provider_name}.{secret}}}}}")),
        })
        .collect();
    Listing::Listed { entries, truncated }
}

/// Whether the resolver would read the whole of `secret` back out of a reference.
fn referenceable(secret: &str) -> bool {
    !secret.is_empty() && !secret.contains("}}") && !secret.ends_with('}') && !secret.contains(['\n', '\r'])
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str)
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn safe_path(path: &str) -> Result<&str, ListError> {
    let path = path.trim_matches('/');
    if path.contains(['?', '#', '%']) || path.split('/').any(|part| part == "..") {
        return Err(ListError::Failed(format!("invalid secret path \"{path}\".")));
    }
    Ok(path)
}

impl Store {
    async fn list(&mut self, location: Location<'_>) -> Result<Found, ListError> {
        self.check_token()?;
        let path = location.path.map(str::trim).filter(|path| !path.is_empty());
        match self.kind {
            VaultKind::Hashicorp => match location.secret.filter(|secret| !secret.is_empty()) {
                Some(secret) => self.list_hashicorp_fields(secret).await,
                None => self.list_hashicorp_paths(path.unwrap_or_default()).await,
            },
            VaultKind::Doppler => self.list_doppler().await,
            VaultKind::Infisical => self.list_infisical(path).await,
            VaultKind::Aws => self.list_aws_secrets().await,
            VaultKind::AwsParameterStore => self.list_parameters().await,
            VaultKind::Azure => self.list_azure().await,
            VaultKind::Scaleway => self.list_scaleway().await,
            VaultKind::Phase => {
                let secrets = self.phase_secrets().await?;
                let mut found = Found::default();
                for key in items(&secrets).filter_map(|entry| entry["key"].as_str()) {
                    found.key(key, key);
                }
                Ok(found)
            }
        }
    }

    fn mount(&self) -> &str {
        self.setting("mount").unwrap_or("secret").trim_matches('/')
    }

    async fn list_hashicorp_paths(&mut self, path: &str) -> Result<Found, ListError> {
        let folder = safe_path(path)?;
        let url = format!("{}/v1/{}/metadata/{folder}", self.hashicorp_url()?, self.mount());
        let response = self
            .hashicorp_get(&url)
            .query([("list", "true")])
            .await
            .map_err(|e| format!("could not reach {}: {e}", self.name))?;
        let mut found = Found::default();
        match response.status().as_u16() {
            // Vault answers an empty folder with 404.
            404 => return Ok(found),
            405 => return Err(ListError::Unsupported),
            200 => {}
            status => {
                return Err(ListError::Failed(format!(
                    "{} returned HTTP {status} for the path list.",
                    self.name
                )));
            }
        }
        let body = response
            .json::<Value>()
            .map_err(|_| format!("{} sent an unreadable response.", self.name))?;
        for child in strings(&body["data"]["keys"]) {
            let full = if folder.is_empty() {
                child.to_string()
            } else {
                format!("{folder}/{child}")
            };
            let kind = if child.ends_with('/') {
                EntryKind::Folder
            } else {
                EntryKind::Secret
            };
            found.names.push((full.trim_end_matches('/').to_string(), kind, None));
        }
        Ok(found)
    }

    /// The `subkeys` endpoint answers with the field names and no values.
    async fn list_hashicorp_fields(&mut self, secret: &str) -> Result<Found, ListError> {
        let path = safe_path(secret)?;
        let url = format!("{}/v1/{}/subkeys/{path}", self.hashicorp_url()?, self.mount());
        let response = self
            .hashicorp_get(&url)
            .await
            .map_err(|e| format!("could not reach {}: {e}", self.name))?;
        match response.status().as_u16() {
            200 => {}
            // Older servers have no `subkeys`, and reading the secret would fetch its values.
            404 | 405 => return Err(ListError::Unsupported),
            status => {
                return Err(ListError::Failed(format!(
                    "{} returned HTTP {status} for the field names of \"{path}\".",
                    self.name
                )));
            }
        }
        let body = response
            .json::<Value>()
            .map_err(|_| format!("{} sent an unreadable response.", self.name))?;
        let mut found = Found::default();
        let fields = body["data"]["subkeys"].as_object();
        // The resolver splits path from field at the last colon.
        for field in fields
            .into_iter()
            .flat_map(|fields| fields.keys())
            .filter(|field| !field.contains(':'))
        {
            found.key(field, format!("{path}:{field}"));
        }
        Ok(found)
    }

    async fn list_doppler(&mut self) -> Result<Found, ListError> {
        let mut query = Vec::new();
        query.extend(self.setting("project").map(|project| ("project", project)));
        query.extend(self.setting("config").map(|config| ("config", config)));
        let url = format!(
            "{}/v3/configs/config/secrets/names",
            self.base_url("apiUrl", "https://api.doppler.com")
        );
        let request = get(&url).token(&self.token).query(&query);
        let body = self.send(request, "the secret names").await?;
        let mut found = Found::default();
        for name in strings(&body["names"]) {
            found.key(name, name);
        }
        Ok(found)
    }

    async fn list_infisical(&mut self, folder: Option<&str>) -> Result<Found, ListError> {
        let base = self.setting("secretPath").unwrap_or("/").to_string();
        let path = folder.map_or_else(|| base.clone(), |folder| format!("/{}", folder.trim_matches('/')));
        let body = self.infisical_secrets(&path).await?;
        let mut found = Found::default();
        let imported = items(&body["imports"]).flat_map(|import| items(&import["secrets"]));
        for key in items(&body["secrets"])
            .chain(imported)
            .filter_map(|entry| entry["secretKey"].as_str())
            .filter(|key| !key.contains(':'))
        {
            if path == base {
                found.key(key, key);
            } else {
                found.key(key, format!("{path}:{key}"));
            }
        }
        Ok(found)
    }

    async fn list_aws_secrets(&mut self) -> Result<Found, ListError> {
        let mut found = Found::default();
        let mut next: Option<String> = None;
        loop {
            let mut body = json!({"MaxResults": 100});
            if let Some(token) = &next {
                body["NextToken"] = json!(token);
            }
            let what = format!("the secret list{}", next.as_deref().unwrap_or_default());
            let page = self
                .aws("secretsmanager", "secretsmanager.ListSecrets", body, &what)
                .await?;
            for name in items(&page["SecretList"]).filter_map(|secret| secret["Name"].as_str()) {
                found.key(name, name);
            }
            next = page["NextToken"].as_str().map(str::to_string);
            if next.is_none() || found.full() {
                found.truncated = next.is_some();
                return Ok(found);
            }
        }
    }

    async fn list_parameters(&mut self) -> Result<Found, ListError> {
        let mut found = Found::default();
        let mut next: Option<String> = None;
        loop {
            let mut body = json!({"MaxResults": 50});
            if let Some(path) = self.parameter_path() {
                body["ParameterFilters"] = json!([{"Key": "Path", "Option": "Recursive", "Values": [path]}]);
            }
            if let Some(token) = &next {
                body["NextToken"] = json!(token);
            }
            let what = format!("the parameter list{}", next.as_deref().unwrap_or_default());
            let page = self.aws("ssm", "AmazonSSM.DescribeParameters", body, &what).await?;
            for name in items(&page["Parameters"]).filter_map(|parameter| parameter["Name"].as_str()) {
                found.key(name, name);
            }
            next = page["NextToken"].as_str().map(str::to_string);
            if next.is_none() || found.full() {
                found.truncated = next.is_some();
                return Ok(found);
            }
        }
    }

    async fn list_azure(&mut self) -> Result<Found, ListError> {
        let vault = self.azure_url()?;
        let token = self.azure_token().await?;
        let mut url = format!("{vault}/secrets?api-version=7.4");
        let mut found = Found::default();
        loop {
            let page = self.send(get(&url).token(&token), "the secret list").await?;
            for id in items(&page["value"]).filter_map(|secret| secret["id"].as_str()) {
                let name = id.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
                found.key(name, name);
            }
            // The token only ever goes back to the configured vault.
            match page["nextLink"]
                .as_str()
                .filter(|link| link.starts_with(&format!("{vault}/")))
            {
                Some(link) if !found.full() => url = link.to_string(),
                link => {
                    found.truncated = link.is_some();
                    return Ok(found);
                }
            }
        }
    }

    async fn list_scaleway(&mut self) -> Result<Found, ListError> {
        let url = format!("{}/secrets", self.scaleway_url()?);
        let project = self.required("projectId", "Project ID")?.to_string();
        let mut found = Found::default();
        for page in 1.. {
            let number = page.to_string();
            let request = client::get(&url)
                .timeout(super::TIMEOUT)
                .header("X-Auth-Token", &self.token)
                .query([
                    ("project_id", project.as_str()),
                    ("page_size", "100"),
                    ("page", number.as_str()),
                ]);
            let body = self.send(request, "the secret list").await?;
            let mut count = 0;
            for secret in items(&body["secrets"]) {
                count += 1;
                let Some(name) = secret["name"].as_str() else {
                    continue;
                };
                let folder = secret["path"].as_str().unwrap_or_default().trim_matches('/');
                let full = if folder.is_empty() {
                    name.to_string()
                } else {
                    format!("{folder}/{name}")
                };
                found.key(full.clone(), full);
            }
            if count < 100 {
                break;
            }
            if found.full() {
                found.truncated = true;
                break;
            }
        }
        Ok(found)
    }
}
