//! libSQL (`sqld`) over its HTTP pipeline API.

use base64::Engine as _;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::Bytes;
use hyper::{Request, header};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::script::Script;
use super::sql::{Dialect, like, split};
use super::{DbTarget, Limits, Listing, Output, Rows, SchemaItem, SchemaRequest, StudioError};

/// `sqld` answers in one body, so the body itself is capped.
const MAX_RESPONSE_BYTES: usize = 8 << 20;

#[derive(Deserialize)]
struct Pipeline<T> {
    results: Vec<Step<T>>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Step<T> {
    Ok { response: StepResponse<T> },
    Error { error: SqlError },
}

#[derive(Deserialize)]
struct StepResponse<T> {
    result: Option<T>,
}

/// One entry per step of a batch; a step skipped after a failure has neither.
#[derive(Deserialize)]
struct BatchResult {
    step_results: Vec<Option<StatementResult>>,
    step_errors: Vec<Option<SqlError>>,
}

#[derive(Deserialize)]
struct SqlError {
    message: String,
}

#[derive(Deserialize)]
struct StatementResult {
    cols: Vec<Column>,
    rows: Vec<Vec<Cell>>,
    #[serde(default)]
    affected_row_count: u64,
}

#[derive(Deserialize)]
struct Column {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Cell {
    Null,
    Integer { value: String },
    Float { value: f64 },
    Text { value: String },
    Blob { base64: String },
}

impl Cell {
    fn into_json(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Integer { value } => value.parse().map_or_else(|_| value.into(), super::integer),
            Self::Float { value } => super::float(value),
            Self::Text { value } => value.into(),
            Self::Blob { base64 } => base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(base64.trim_end_matches('='))
                .map_or_else(|_| base64.into(), |raw| format!("\\x{}", hex::encode(raw)).into()),
        }
    }
}

async fn post(target: &DbTarget, payload: Value) -> Result<Vec<u8>, StudioError> {
    let unreachable = |error: &dyn std::fmt::Display| StudioError::Unreachable(format!("libSQL: {error}"));
    let mut request = Request::post(format!("http://{}:{}/v2/pipeline", target.host, target.port))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(password) = &target.password {
        let credentials = format!("{}:{password}", target.user.as_deref().unwrap_or("admin"));
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
        request = request.header(header::AUTHORIZATION, format!("Basic {encoded}"));
    }
    let request = request
        .body(Full::new(Bytes::from(payload.to_string())))
        .map_err(|error| unreachable(&error))?;

    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let response = client.request(request).await.map_err(|error| unreachable(&error))?;
    let status = response.status();
    if !status.is_success() {
        return Err(StudioError::Unreachable(format!("libSQL answered {status}.")));
    }
    Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
        .collect()
        .await
        .map(|body| body.to_bytes().into())
        .map_err(|error| {
            if error.is::<LengthLimitError>() {
                StudioError::invalid("The result is too large. Add a LIMIT clause.")
            } else {
                unreachable(&error)
            }
        })
}

/// Sends one request on a fresh stream and returns what it produced.
async fn pipeline<T: DeserializeOwned>(target: &DbTarget, request: Value) -> Result<T, StudioError> {
    let body = post(target, json!({ "requests": [request, { "type": "close" }] })).await?;
    let pipeline: Pipeline<Value> = serde_json::from_slice(&body).map_err(|_| unreadable())?;
    match pipeline.results.into_iter().next() {
        Some(Step::Ok {
            response: StepResponse { result: Some(result) },
        }) => serde_json::from_value(result).map_err(|_| unreadable()),
        Some(Step::Error { error }) => Err(StudioError::invalid(error.message)),
        _ => Err(no_result()),
    }
}

fn unreadable() -> StudioError {
    StudioError::Unreachable("libSQL sent a reply that could not be read.".into())
}

fn no_result() -> StudioError {
    StudioError::Unreachable("libSQL sent no result.".into())
}

async fn execute(target: &DbTarget, sql: &str, args: Value) -> Result<StatementResult, StudioError> {
    pipeline(
        target,
        json!({ "type": "execute", "stmt": { "sql": sql, "args": args } }),
    )
    .await
}

/// A batch rather than several requests, because a pipeline carries on past a failed request
/// while a batch step can require the one before it to have succeeded.
async fn batch(target: &DbTarget, statements: &[&str]) -> Result<BatchResult, StudioError> {
    let steps: Vec<Value> = statements
        .iter()
        .enumerate()
        .map(|(index, sql)| {
            let mut step = json!({ "stmt": { "sql": sql, "args": [] } });
            if index > 0 {
                step["condition"] = json!({ "type": "ok", "step": index - 1 });
            }
            step
        })
        .collect();
    pipeline(target, json!({ "type": "batch", "batch": { "steps": steps } })).await
}

fn output(result: StatementResult, limits: Limits) -> Output {
    let columns: Vec<String> = result
        .cols
        .into_iter()
        .map(|col| col.name.unwrap_or_default())
        .collect();
    let mut rows = Rows::new(limits);
    for row in result.rows {
        if !rows.push(row.into_iter().map(Cell::into_json).collect()) {
            break;
        }
    }
    let affected = columns.is_empty().then_some(result.affected_row_count);
    let mut output = rows.into_output(columns);
    output.affected_rows = affected;
    output
}

pub(super) async fn query(
    target: &DbTarget,
    sql: &str,
    read_only: bool,
    limits: Limits,
    script: &mut Script,
) -> Result<Output, StudioError> {
    let statements = split(sql, Dialect::Sqlite, read_only)?;
    if let [statement] = statements[..] {
        return Ok(output(execute(target, statement, json!([])).await?, limits));
    }
    let found = batch(target, &statements).await?;
    let mut results = found.step_results.into_iter();
    let mut errors = found.step_errors.into_iter();
    script.expect(statements.len());
    for _ in &statements {
        script.start_next();
        if let Some(error) = errors.next().flatten() {
            return Err(StudioError::invalid(error.message));
        }
        let result = results.next().flatten().ok_or_else(no_result)?;
        script.record(output(result, limits));
    }
    Ok(script.finish())
}

pub(super) async fn schema(target: &DbTarget, request: &SchemaRequest) -> Result<Listing, StudioError> {
    let offset = request.offset()?;
    let args = json!([
        { "type": "text", "value": like(request.pattern()) },
        { "type": "integer", "value": (request.page_size() + 1).to_string() },
        { "type": "integer", "value": offset.to_string() },
    ]);
    let found = execute(
        target,
        "SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite!_%' ESCAPE '!' \
         AND name LIKE ? ESCAPE '!' ORDER BY name LIMIT ? OFFSET ?",
        args,
    )
    .await?;
    let items = found
        .rows
        .into_iter()
        .filter_map(|row| {
            let mut cells = row.into_iter().map(Cell::into_json);
            Some(SchemaItem {
                name: cells.next()?.as_str()?.to_string(),
                kind: cells.next()?.as_str()?.to_string(),
                schema: None,
                row_count: None,
            })
        })
        .collect();
    Ok(super::page(items, offset, request.page_size(), Vec::new()))
}
