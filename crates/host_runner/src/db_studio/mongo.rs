//! MongoDB: queries are database command documents, e.g. `{"find": "users", "filter": {}}`.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use mongodb::bson::{Bson, Document, doc};
use mongodb::options::{ClientOptions, Credential, ServerAddress};
use mongodb::{Client, Database};
use serde_json::Value;

use super::{DbTarget, Limits, Listing, Output, Rows, SchemaItem, SchemaRequest, StudioError};

const DEFAULT_DATABASE: &str = "test";
const SYSTEM_DATABASES: [&str; 3] = ["admin", "config", "local"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Find,
    Aggregate,
    ListCollections,
    ListIndexes,
    /// Reads that answer with one document.
    Report,
    Other,
}

impl Command {
    fn of(name: &str) -> Self {
        match name {
            "find" => Self::Find,
            "aggregate" => Self::Aggregate,
            "listCollections" => Self::ListCollections,
            "listIndexes" => Self::ListIndexes,
            "count" | "distinct" | "listDatabases" | "dbStats" | "collStats" | "ping" | "buildInfo"
            | "serverStatus" => Self::Report,
            _ => Self::Other,
        }
    }

    fn has_cursor(self) -> bool {
        matches!(
            self,
            Self::Find | Self::Aggregate | Self::ListCollections | Self::ListIndexes
        )
    }
}

/// A parsed command, ready to send, with the database it names through `$db`.
#[derive(Debug)]
pub struct Parsed {
    pub database: Option<String>,
    pub command: Document,
}

/// The first key names the command, as it does on the wire.
pub fn parse(query: &str, read_only: bool) -> Result<Parsed, StudioError> {
    let mut command: Document = serde_json::from_str(query).map_err(|error| {
        StudioError::invalid(format!(
            "Enter a command document such as {{\"find\": \"users\"}}: {error}"
        ))
    })?;
    let database = match command.remove("$db") {
        None => None,
        Some(Bson::String(name)) => Some(name),
        Some(_) => return Err(StudioError::invalid("`$db` must be a database name.")),
    };
    let Some(name) = command.keys().next() else {
        return Err(StudioError::invalid("Enter a command."));
    };
    if read_only {
        if Command::of(name) == Command::Other {
            return Err(StudioError::read_only(format!(
                "`{name}` is not allowed in read-only mode."
            )));
        }
        if command.values().any(writes) {
            return Err(StudioError::read_only(
                "$out and $merge are not allowed in read-only mode.",
            ));
        }
    }
    Ok(Parsed { database, command })
}

/// Has the server itself give up, so that an abandoned command, a write above all, does not run
/// on. A shorter limit the command already asks for is kept; 0 would mean none.
pub fn bound_time(command: &mut Document, timeout: Duration) {
    let limit = timeout.as_millis() as i64;
    let asked = match command.get("maxTimeMS") {
        Some(Bson::Int32(ms)) => i64::from(*ms),
        Some(Bson::Int64(ms)) => *ms,
        _ => 0,
    };
    if !(1..=limit).contains(&asked) {
        command.insert("maxTimeMS", limit);
    }
}

/// Whether a pipeline stage that writes appears at any depth.
fn writes(value: &Bson) -> bool {
    match value {
        Bson::Document(document) => document
            .iter()
            .any(|(key, value)| key == "$out" || key == "$merge" || writes(value)),
        Bson::Array(values) => values.iter().any(writes),
        _ => false,
    }
}

fn mongo_error(error: mongodb::error::Error) -> StudioError {
    use mongodb::error::ErrorKind;
    match *error.kind {
        ErrorKind::Command(ref command) if command.code == 50 => {
            StudioError::Timeout("The query ran out of time.".into())
        }
        ErrorKind::Command(ref command) => StudioError::invalid(command.message.clone()),
        _ => StudioError::Unreachable(format!("MongoDB: {error}")),
    }
}

async fn client(target: &DbTarget, limits: Limits) -> Result<Client, StudioError> {
    let mut options = ClientOptions::builder()
        .hosts(vec![ServerAddress::Tcp {
            host: target.host.clone(),
            port: Some(target.port),
        }])
        .direct_connection(true)
        .connect_timeout(limits.timeout)
        // Below the overall deadline, so a refused connection reads as one rather than as a timeout.
        .server_selection_timeout(limits.timeout.mul_f32(0.8))
        .build();
    if let Some(password) = &target.password {
        options.credential = Some(
            Credential::builder()
                .username(target.user.clone().unwrap_or_else(|| "root".into()))
                .password(password.clone())
                .source("admin".to_string())
                .build(),
        );
    }
    Client::with_options(options).map_err(mongo_error)
}

/// A document value as plain JSON: ids and dates as strings, the rest as relaxed extended JSON.
pub fn json(value: Bson) -> Value {
    match value {
        Bson::ObjectId(id) => id.to_hex().into(),
        Bson::DateTime(at) => at.try_to_rfc3339_string().map_or(Value::Null, Value::from),
        Bson::Int64(n) => super::integer(n),
        Bson::Document(document) => Value::Object(document.into_iter().map(|(k, v)| (k, json(v))).collect()),
        Bson::Array(values) => Value::Array(values.into_iter().map(json).collect()),
        other => other.into_relaxed_extjson(),
    }
}

/// Documents as a table whose columns are every top-level field, `_id` first.
pub fn table(documents: Vec<Document>, limits: Limits) -> Output {
    let mut columns: Vec<String> = Vec::new();
    // A set and a map, not scans of the columns: one document may hold hundreds of thousands of keys.
    let mut seen = HashSet::new();
    for key in documents.iter().flat_map(Document::keys) {
        if seen.insert(key.as_str()) {
            columns.push(key.clone());
        }
    }
    columns.sort_by_key(|column| column != "_id");
    let at: HashMap<&str, usize> = columns.iter().enumerate().map(|(i, c)| (c.as_str(), i)).collect();
    let mut rows = Rows::new(limits);
    for document in documents {
        let mut cells = vec![Value::Null; columns.len()];
        for (key, value) in document {
            if let Some(&i) = at.get(key.as_str()) {
                cells[i] = json(value);
            }
        }
        if !rows.push(cells) {
            break;
        }
    }
    rows.into_output(columns)
}

async fn documents(database: &Database, command: Document, limits: Limits) -> Result<Output, StudioError> {
    let mut cursor = database.run_cursor_command(command).await.map_err(mongo_error)?;
    let mut documents = Vec::new();
    let mut size = 0;
    // One past the cap, so `table` can tell the result was cut.
    while documents.len() <= limits.rows && size <= limits.bytes && cursor.advance().await.map_err(mongo_error)? {
        size += cursor.current().as_bytes().len();
        documents.push(cursor.deserialize_current().map_err(mongo_error)?);
    }
    Ok(table(documents, limits))
}

pub(super) async fn query(
    target: &DbTarget,
    text: &str,
    read_only: bool,
    limits: Limits,
) -> Result<Output, StudioError> {
    let Parsed { database, mut command } = parse(text, read_only)?;
    let name = command.keys().next().cloned().unwrap_or_default();
    let kind = Command::of(&name);
    let database = database
        .or_else(|| target.database.clone())
        .unwrap_or_else(|| DEFAULT_DATABASE.into());
    let database = client(target, limits).await?.database(&database);
    bound_time(&mut command, limits.timeout);

    if kind.has_cursor() {
        if kind == Command::Find && !command.contains_key("limit") {
            command.insert("limit", limits.rows as i64 + 1);
        }
        if kind == Command::Aggregate && !command.contains_key("cursor") {
            command.insert("cursor", doc! {});
        }
        return documents(&database, command, limits).await;
    }

    let mut reply = database.run_command(command).await.map_err(mongo_error)?;
    for internal in ["ok", "operationTime", "$clusterTime"] {
        reply.remove(internal);
    }
    let affected = (kind == Command::Other)
        .then(|| reply.get("n"))
        .flatten()
        .and_then(|n| n.as_i64().or_else(|| n.as_i32().map(i64::from)))
        .and_then(|n| u64::try_from(n).ok());
    let mut output = table(vec![reply], limits);
    output.affected_rows = affected;
    Ok(output)
}

pub(super) async fn schema(target: &DbTarget, request: &SchemaRequest, limits: Limits) -> Result<Listing, StudioError> {
    let offset = request.offset()?;
    let client = client(target, limits).await?;
    let listed = client.list_database_names().await;
    let (databases, browsed) = match &target.database {
        Some(database) => (listed.unwrap_or_default(), vec![database.clone()]),
        None => {
            let listed = listed.map_err(mongo_error)?;
            let browsed = listed
                .iter()
                .filter(|name| !SYSTEM_DATABASES.contains(&name.as_str()))
                .cloned()
                .collect();
            (listed, browsed)
        }
    };
    let pattern = request.pattern().to_lowercase();
    let mut found = Vec::new();
    for database in browsed {
        let mut names = client
            .database(&database)
            .list_collection_names()
            .await
            .map_err(mongo_error)?;
        names.retain(|name| !name.starts_with("system.") && name.to_lowercase().contains(&pattern));
        names.sort();
        found.extend(names.into_iter().map(|name| (database.clone(), name)));
    }

    let mut items = Vec::new();
    for (database, name) in found.into_iter().skip(offset as usize).take(request.page_size() + 1) {
        // Views cannot be counted this way.
        let count = client
            .database(&database)
            .collection::<Document>(&name)
            .estimated_document_count()
            .await;
        items.push(SchemaItem {
            row_count: count.ok().and_then(|n| i64::try_from(n).ok()),
            name,
            schema: Some(database),
            kind: "collection".into(),
        });
    }
    Ok(super::page(items, offset, request.page_size(), databases))
}
