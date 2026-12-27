//! `/api/v1` over HTTP. Responses stay as JSON values, so `--json` prints what the panel sent.

use std::time::Duration;

use reqwest::{Method, StatusCode, header};
use serde_json::Value;

use crate::error::{Error, Exit, Result};

const ATTEMPTS: u32 = 4;

pub struct Client {
    http: reqwest::Client,
    base: String,
    token: Option<String>,
}

/// Whether sending a request twice is harmless: reads, and writes that carry a `request_id`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    Safe,
    Never,
}

impl Client {
    pub fn new(url: &str, token: Option<String>) -> Result<Self> {
        if token
            .as_deref()
            .is_some_and(|token| header::HeaderValue::from_str(token).is_err())
        {
            return Err(Error::new(
                Exit::Auth,
                "The API token contains characters no token has.",
            ));
        }
        if url.starts_with("http://") && !is_loopback(url) {
            eprintln!("warning: {url} is not HTTPS, so the token travels unencrypted.");
        }
        let http = reqwest::Client::builder()
            .user_agent(concat!("openoxide-cli/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            // A redirect could carry the token, or a write, somewhere else.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| Error::general(format!("Cannot start the HTTP client: {error}")))?;

        Ok(Self {
            http,
            base: url.to_string(),
            token,
        })
    }

    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        self.send(Method::GET, path, query, None, Retry::Safe).await
    }

    pub async fn post(&self, path: &str, body: Option<&Value>, retry: Retry) -> Result<Value> {
        self.send(Method::POST, path, &[], body, retry).await
    }

    /// Every item of a paginated list.
    pub async fn list(&self, path: &str, query: &[(&str, String)]) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut query = query.to_vec();
            query.push(("max_page_size", "100".to_string()));
            if let Some(token) = &page_token {
                query.push(("page_token", token.clone()));
            }
            let mut page = self.get(path, &query).await?;
            match page.get_mut("results").map(Value::take) {
                Some(Value::Array(results)) => items.extend(results),
                _ => return Err(Error::general("The panel answered with something that is not a list.")),
            }
            let next = page["next_page_token"].as_str().map(str::to_string);
            if next.is_none() || next == page_token {
                return Ok(items);
            }
            page_token = next;
        }
    }

    /// `Value::Null` for an empty answer.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        retry: Retry,
    ) -> Result<Value> {
        let url = format!("{}/api{path}", self.base);
        let mut attempt = 1;
        loop {
            let mut request = self
                .http
                .request(method.clone(), &url)
                .header(header::ACCEPT, "application/json");
            if !query.is_empty() {
                request = request.query(query);
            }
            if let Some(token) = &self.token {
                request = request.bearer_auth(token);
            }
            if let Some(body) = body {
                request = request.json(body);
            }

            let again = retry == Retry::Safe && attempt < ATTEMPTS;
            let pause = Duration::from_millis(300) * attempt;
            let response = match request.send().await {
                Ok(response) => response,
                Err(error) if again && !error.is_builder() => {
                    eprintln!("Cannot reach the panel, retrying...");
                    tokio::time::sleep(pause).await;
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(Error::general(format!("Cannot reach {}: {}", self.base, cause(&error)))),
            };

            let status = response.status();
            if again && is_transient(status) {
                let asked = response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok()?.parse().ok())
                    .map(|seconds: u64| Duration::from_secs(seconds.min(30)));
                eprintln!("The panel answered {status}, retrying...");
                tokio::time::sleep(asked.unwrap_or(pause)).await;
                attempt += 1;
                continue;
            }
            let bytes = match response.bytes().await {
                Ok(bytes) => bytes,
                Err(_) if again => {
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(Error::general(format!("The answer was cut off: {}", cause(&error)))),
            };

            if !status.is_success() {
                return Err(self.failure(status, &bytes));
            }
            if bytes.is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_slice(&bytes)
                .map_err(|_| Error::general("The panel did not answer with JSON. Is this an OpenOxide panel URL?"));
        }
    }

    fn failure(&self, status: StatusCode, bytes: &[u8]) -> Error {
        let exit = match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Exit::Auth,
            StatusCode::NOT_FOUND => Exit::NotFound,
            StatusCode::CONFLICT => Exit::Conflict,
            _ => Exit::General,
        };
        let body: Value = serde_json::from_slice(bytes).unwrap_or_default();
        let mut message = match body["message"].as_str() {
            Some(message) if !message.is_empty() => message.to_string(),
            _ => format!("The panel answered {status}."),
        };
        if status == StatusCode::UNPROCESSABLE_ENTITY
            && let Some(errors) = body["errors"].as_object()
        {
            for (field, problems) in errors {
                let problems: Vec<_> = problems
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if !problems.is_empty() {
                    message.push_str(&format!("\n  {field}: {}", problems.join(" ")));
                }
            }
        }
        if let Some(code) = body["code"].as_str() {
            message.push_str(&format!(" [{code}]"));
        }
        if let Some(token) = self.token.as_deref().filter(|token| !token.is_empty()) {
            message = message.replace(token, "<token>");
        }
        Error::new(exit, message)
    }
}

fn is_transient(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

fn is_loopback(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    })
}

/// The innermost reason, which is the part that says what to fix.
fn cause(error: &dyn std::error::Error) -> String {
    let mut error = error;
    while let Some(source) = error.source() {
        error = source;
    }
    error.to_string()
}
