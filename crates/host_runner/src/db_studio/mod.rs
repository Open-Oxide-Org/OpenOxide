//! Database studio: lists and queries a database reachable from this host with native drivers,
//! under a timeout, row and byte caps, and an optional read-only guard.

pub mod discover;
pub mod libsql;
pub mod mongo;
pub mod redis;
pub mod script;
pub mod sql;
pub mod wire;

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use script::Script;

pub const DEFAULT_TIMEOUT_SECS: u32 = 10;
pub const MAX_TIMEOUT_SECS: u32 = 30;
pub const DEFAULT_ROWS: u32 = 200;
pub const MAX_ROWS: u32 = 1000;
pub const MAX_RESULT_BYTES: usize = 2 << 20;
const MAX_CELL_BYTES: usize = 64 << 10;
/// Beyond this a JSON number loses precision in a browser.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbEngine {
    Postgres,
    MySql,
    MariaDb,
    MongoDb,
    Redis,
    LibSql,
}

impl DbEngine {
    pub fn target_kind(self) -> TargetKind {
        match self {
            Self::Postgres | Self::MySql | Self::MariaDb | Self::LibSql => TargetKind::Table,
            Self::MongoDb => TargetKind::Collection,
            Self::Redis => TargetKind::Key,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    Table,
    Collection,
    Key,
}

/// The longest name MySQL takes; PostgreSQL and MongoDB stop one short of it.
const MAX_DATABASE_NAME: usize = 64;
/// What a Redis server has unless configured otherwise.
const REDIS_DATABASES: u16 = 16;

/// Where and as whom to connect. Deliberately not serializable: it holds the password.
#[derive(Clone)]
pub struct DbTarget {
    pub engine: DbEngine,
    pub host: String,
    pub port: u16,
    pub database: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
}

impl DbTarget {
    /// Switches to another database of the same server; an empty name keeps the service's own.
    pub fn select_database(&mut self, name: Option<&str>) -> Result<(), StudioError> {
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok(());
        };
        let valid = match self.engine {
            DbEngine::Redis => name.bytes().all(|byte| byte.is_ascii_digit()) && name.parse::<u16>().is_ok(),
            DbEngine::LibSql => return Err(StudioError::invalid("libSQL has a single database.")),
            _ => {
                name.chars().count() <= MAX_DATABASE_NAME
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '$'))
            }
        };
        if !valid {
            return Err(StudioError::invalid("Invalid database name."));
        }
        self.database = Some(name.to_string());
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SchemaRequest {
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

impl SchemaRequest {
    pub fn page_size(&self) -> usize {
        self.limit.unwrap_or(DEFAULT_ROWS).clamp(1, MAX_ROWS) as usize
    }

    pub fn pattern(&self) -> &str {
        self.pattern.as_deref().map(str::trim).unwrap_or_default()
    }

    /// The cursor of engines that page by position.
    pub(crate) fn offset(&self) -> Result<u64, StudioError> {
        match self.cursor.as_deref().filter(|cursor| !cursor.is_empty()) {
            None => Ok(0),
            Some(cursor) => cursor.parse().map_err(|_| StudioError::invalid("Invalid cursor.")),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct StudioQueryRequest {
    pub query: String,
    #[serde(default = "read_only_by_default")]
    pub read_only: bool,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
}

fn read_only_by_default() -> bool {
    true
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub rows: usize,
    pub bytes: usize,
    pub timeout: Duration,
}

impl Limits {
    pub fn new(rows: Option<u32>, timeout_secs: Option<u32>) -> Self {
        let timeout = timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS).clamp(1, MAX_TIMEOUT_SECS);
        Self {
            rows: rows.unwrap_or(DEFAULT_ROWS).clamp(1, MAX_ROWS) as usize,
            bytes: MAX_RESULT_BYTES,
            timeout: Duration::from_secs(timeout.into()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SchemaPage {
    pub engine: DbEngine,
    pub database: Option<String>,
    /// What can be switched to; empty when an older agent answered.
    pub databases: Vec<String>,
    pub target_kind: TargetKind,
    pub items: Vec<SchemaItem>,
    pub cursor: Option<String>,
}

/// What a driver finds for a schema page.
pub(crate) struct Listing {
    pub items: Vec<SchemaItem>,
    pub cursor: Option<String>,
    pub databases: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct SchemaItem {
    pub name: String,
    pub schema: Option<String>,
    pub row_count: Option<i64>,
    /// `table`, `view`, `collection`, or the Redis type of a key.
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Serialize)]
pub struct StudioQueryResult {
    pub engine: DbEngine,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub row_count: usize,
    pub truncated: bool,
    pub affected_rows: Option<u64>,
    pub elapsed_ms: u64,
    pub notice: Option<String>,
}

/// What a driver produces; `query` adds the engine and timing.
#[derive(Debug, Default)]
pub struct Output {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub truncated: bool,
    pub affected_rows: Option<u64>,
    pub notice: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StudioError {
    ReadOnly(String),
    Invalid(String),
    Timeout(String),
    Unreachable(String),
}

impl StudioError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    pub fn read_only(message: impl Into<String>) -> Self {
        Self::ReadOnly(message.into())
    }

    pub fn message(&self) -> &str {
        match self {
            Self::ReadOnly(message) | Self::Invalid(message) | Self::Timeout(message) | Self::Unreachable(message) => {
                message
            }
        }
    }

    /// Drivers quote what they were given; the password must not travel back with the error.
    fn redact(mut self, password: Option<&str>) -> Self {
        if let Some(password) = password.filter(|password| !password.is_empty()) {
            let (Self::ReadOnly(message)
            | Self::Invalid(message)
            | Self::Timeout(message)
            | Self::Unreachable(message)) = &mut self;
            *message = message.replace(password, "********");
        }
        self
    }
}

impl std::fmt::Display for StudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for StudioError {}

/// Collects result rows until the row or byte cap is reached.
pub struct Rows {
    limits: Limits,
    bytes: usize,
    pub rows: Vec<Vec<Value>>,
    pub truncated: bool,
    full: bool,
}

impl Rows {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            bytes: 0,
            rows: Vec::new(),
            truncated: false,
            full: false,
        }
    }

    /// `false` once a cap is hit; the driver stops reading.
    pub fn push(&mut self, mut row: Vec<Value>) -> bool {
        if self.rows.len() >= self.limits.rows {
            self.truncated = true;
            return false;
        }
        for cell in &mut row {
            self.truncated |= shorten(cell);
        }
        let size = serde_json::to_vec(&row).map_or(0, |json| json.len());
        if self.bytes + size > self.limits.bytes {
            self.truncated = true;
            return false;
        }
        self.bytes += size;
        self.rows.push(row);
        true
    }

    /// Like `push`, but once a cap is hit every later row is refused too, for drivers that
    /// read the rest of a result without keeping it.
    pub fn push_until_full(&mut self, row: Vec<Value>) -> bool {
        self.full = self.full || !self.push(row);
        !self.full
    }

    pub fn into_output(self, columns: Vec<String>) -> Output {
        Output {
            columns,
            rows: self.rows,
            truncated: self.truncated,
            ..Output::default()
        }
    }
}

/// Cuts an oversized cell down to its beginning, as text.
fn shorten(cell: &mut Value) -> bool {
    let text = match cell {
        Value::String(text) if text.len() > MAX_CELL_BYTES => std::mem::take(text),
        Value::Array(_) | Value::Object(_) => match serde_json::to_string(cell) {
            Ok(text) if text.len() > MAX_CELL_BYTES => text,
            _ => return false,
        },
        _ => return false,
    };
    let mut end = MAX_CELL_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    *cell = Value::String(format!("{}…", &text[..end]));
    true
}

pub fn integer(value: i64) -> Value {
    if value.unsigned_abs() > MAX_SAFE_INTEGER {
        value.to_string().into()
    } else {
        value.into()
    }
}

pub fn unsigned(value: u64) -> Value {
    if value > MAX_SAFE_INTEGER {
        value.to_string().into()
    } else {
        value.into()
    }
}

/// JSON has no NaN or infinity, so those stay text.
pub fn float(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or_else(|| value.to_string().into(), Value::Number)
}

/// A JSON column's value. A browser would round a number beyond a double's precision, so a
/// document holding one travels as its exact text instead.
pub fn json_text(text: &str) -> Value {
    match serde_json::from_str(text) {
        Ok(value) if !loses_precision(text) => value,
        _ => text.into(),
    }
}

/// Whether any number in this valid JSON reads back differently once it has been a double.
fn loses_precision(json: &str) -> bool {
    let mut chars = json.char_indices();
    while let Some((start, c)) = chars.next() {
        if c == '"' {
            while let Some((_, c)) = chars.next() {
                match c {
                    '\\' => drop(chars.next()),
                    '"' => break,
                    _ => {}
                }
            }
        } else if c == '-' || c.is_ascii_digit() {
            let rest = &json[start..];
            let end = rest
                .find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E'))
                .unwrap_or(rest.len());
            let number = &rest[..end];
            let double = number.parse::<f64>().ok().filter(|double| double.is_finite());
            if double.is_none_or(|double| significant(number) != significant(&format!("{double:e}"))) {
                return true;
            }
            for _ in 1..end {
                chars.next();
            }
        }
    }
    false
}

/// The digits that carry a number's value, leaving out sign, point, exponent and padding zeros.
fn significant(number: &str) -> String {
    let mantissa = number.split(['e', 'E']).next().unwrap_or_default();
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    digits.trim_matches('0').to_string()
}

/// Text when the bytes are text, `\x…` hex otherwise.
pub fn bytes(value: &[u8]) -> Value {
    match std::str::from_utf8(value) {
        Ok(text) => text.into(),
        Err(_) => format!("\\x{}", hex::encode(value)).into(),
    }
}

async fn bounded<T>(
    limits: Limits,
    password: Option<&str>,
    work: impl Future<Output = Result<T, StudioError>>,
) -> Result<T, StudioError> {
    tokio::time::timeout(limits.timeout, work)
        .await
        .unwrap_or_else(|_| {
            Err(StudioError::Timeout(format!(
                "The database did not answer within {} seconds.",
                limits.timeout.as_secs()
            )))
        })
        .map_err(|error| error.redact(password))
}

pub async fn schema(target: &DbTarget, request: &SchemaRequest) -> Result<SchemaPage, StudioError> {
    let limits = Limits::new(request.limit, None);
    let work = async {
        match target.engine {
            DbEngine::Postgres => sql::postgres_schema(target, request, limits).await,
            DbEngine::MySql | DbEngine::MariaDb => sql::mysql_schema(target, request, limits).await,
            DbEngine::MongoDb => mongo::schema(target, request, limits).await,
            DbEngine::Redis => redis::schema(target, request, limits).await,
            DbEngine::LibSql => libsql::schema(target, request).await,
        }
    };
    let listing = bounded(limits, target.password.as_deref(), work).await?;
    let database = match target.engine {
        DbEngine::Redis => target.database.clone().or_else(|| Some("0".into())),
        _ => target.database.clone(),
    };
    let mut databases = listing.databases;
    // Listing is best effort: a user may be refused it and still browse its own database.
    if databases.is_empty() {
        databases.extend(database.clone());
    }
    if target.engine != DbEngine::Redis {
        databases.sort();
    }
    Ok(SchemaPage {
        engine: target.engine,
        database,
        databases,
        target_kind: target.engine.target_kind(),
        items: listing.items,
        cursor: listing.cursor,
    })
}

pub async fn query(target: &DbTarget, request: &StudioQueryRequest) -> Result<StudioQueryResult, StudioError> {
    let limits = Limits::new(request.limit, request.timeout_secs);
    let text = request.query.trim();
    if text.is_empty() {
        return Err(StudioError::invalid("Enter a query."));
    }
    let read_only = request.read_only;
    let started = Instant::now();
    let mut script = Script::default();
    let work = async {
        match target.engine {
            DbEngine::Postgres => sql::postgres_query(target, text, read_only, limits, &mut script).await,
            DbEngine::MySql | DbEngine::MariaDb => sql::mysql_query(target, text, read_only, limits, &mut script).await,
            DbEngine::MongoDb => mongo::query(target, text, read_only, limits).await,
            DbEngine::Redis => redis::query(target, text, read_only, limits, &mut script).await,
            DbEngine::LibSql => libsql::query(target, text, read_only, limits, &mut script).await,
        }
    };
    let output = bounded(limits, target.password.as_deref(), work)
        .await
        .map_err(|error| script.explain(error, read_only))?;
    Ok(StudioQueryResult {
        engine: target.engine,
        row_count: output.rows.len(),
        columns: output.columns,
        rows: output.rows,
        truncated: output.truncated,
        affected_rows: output.affected_rows,
        elapsed_ms: started.elapsed().as_millis() as u64,
        notice: output.notice,
    })
}

/// Splits a page fetched with one extra item into the page and the next offset cursor.
pub(crate) fn page(mut items: Vec<SchemaItem>, offset: u64, size: usize, databases: Vec<String>) -> Listing {
    let next = (items.len() > size).then(|| (offset + size as u64).to_string());
    items.truncate(size);
    Listing {
        items,
        cursor: next,
        databases,
    }
}
