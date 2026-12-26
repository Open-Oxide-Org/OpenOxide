//! The SQL statement splitter and guard, and the PostgreSQL and MySQL/MariaDB drivers.

use std::pin::pin;
use std::time::Duration;

use futures_util::StreamExt;
use mysql_async::consts::ColumnType;
use mysql_async::prelude::Queryable;
use serde_json::Value;
use tokio_postgres::types::Type;
use tokio_postgres::{NoTls, SimpleQueryMessage};

use super::script::Script;
use super::{DbEngine, DbTarget, Limits, Listing, Output, Rows, SchemaItem, SchemaRequest, StudioError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
    MySql,
    Sqlite,
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// A quoted identifier: never a keyword, but it can still name a function.
    Quoted(String),
    /// A string literal, whose text never matters.
    Literal,
    Symbol(char),
}

pub const MAX_STATEMENTS: usize = 100;
const ROLLBACK_WAIT: Duration = Duration::from_millis(500);

struct Statement<'a> {
    text: &'a str,
    tokens: Vec<Token>,
}

/// Words that write, lock, change the session or leave the database, unless they only name a column.
const WRITE_WORDS: [&str; 32] = [
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
    "UPSERT",
    "DROP",
    "CREATE",
    "ALTER",
    "TRUNCATE",
    "GRANT",
    "REVOKE",
    "COPY",
    "CALL",
    "DO",
    "LOCK",
    "VACUUM",
    "REINDEX",
    "CLUSTER",
    "ATTACH",
    "DETACH",
    "INTO",
    "SET",
    "RESET",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "PREPARE",
    "EXECUTE",
    "DEALLOCATE",
    "HANDLER",
    "RENAME",
];

/// Functions with effects a read-only transaction does not stop.
const UNSAFE_FUNCTIONS: [&str; 54] = [
    "PG_TERMINATE_BACKEND",
    "PG_CANCEL_BACKEND",
    "PG_RELOAD_CONF",
    "PG_ROTATE_LOGFILE",
    "PG_READ_FILE",
    "PG_READ_BINARY_FILE",
    "PG_LS_DIR",
    "PG_PROMOTE",
    "LO_IMPORT",
    "LO_EXPORT",
    "DBLINK",
    "DBLINK_EXEC",
    "SET_CONFIG",
    "LOAD_FILE",
    "LOAD_EXTENSION",
    "SYS_EXEC",
    "SYS_EVAL",
    "DBLINK_OPEN",
    "DBLINK_SEND_QUERY",
    "PG_NOTIFY",
    "PG_SWITCH_WAL",
    "PG_CREATE_RESTORE_POINT",
    "PG_BACKUP_START",
    "PG_BACKUP_STOP",
    "PG_START_BACKUP",
    "PG_STOP_BACKUP",
    "PG_WAL_REPLAY_PAUSE",
    "PG_WAL_REPLAY_RESUME",
    "PG_LOG_BACKEND_MEMORY_CONTEXTS",
    "PG_LOG_STANDBY_SNAPSHOT",
    "PG_STAT_RESET",
    "PG_STAT_RESET_SHARED",
    "PG_STAT_RESET_SLRU",
    "PG_STAT_RESET_SINGLE_TABLE_COUNTERS",
    "PG_STAT_RESET_SINGLE_FUNCTION_COUNTERS",
    "PG_STAT_RESET_REPLICATION_SLOT",
    "PG_STAT_RESET_SUBSCRIPTION_STATS",
    "PG_STAT_STATEMENTS_RESET",
    "PG_CREATE_PHYSICAL_REPLICATION_SLOT",
    "PG_CREATE_LOGICAL_REPLICATION_SLOT",
    "PG_COPY_PHYSICAL_REPLICATION_SLOT",
    "PG_COPY_LOGICAL_REPLICATION_SLOT",
    "PG_DROP_REPLICATION_SLOT",
    "PG_REPLICATION_SLOT_ADVANCE",
    "PG_LOGICAL_SLOT_GET_CHANGES",
    "PG_LOGICAL_SLOT_GET_BINARY_CHANGES",
    "PG_LOGICAL_EMIT_MESSAGE",
    "PG_REPLICATION_ORIGIN_CREATE",
    "PG_REPLICATION_ORIGIN_DROP",
    "PG_REPLICATION_ORIGIN_ADVANCE",
    "PG_REPLICATION_ORIGIN_SESSION_SETUP",
    "PG_REPLICATION_ORIGIN_SESSION_RESET",
    "PG_REPLICATION_ORIGIN_XACT_SETUP",
    "PG_REPLICATION_ORIGIN_XACT_RESET",
];

/// SQLite pragmas that only read; `true` marks those that take an argument without writing it.
const READ_PRAGMAS: [(&str, bool); 12] = [
    ("TABLE_INFO", true),
    ("TABLE_XINFO", true),
    ("TABLE_LIST", true),
    ("INDEX_LIST", true),
    ("INDEX_INFO", true),
    ("INDEX_XINFO", true),
    ("FOREIGN_KEY_LIST", true),
    ("DATABASE_LIST", false),
    ("COMPILE_OPTIONS", false),
    ("PAGE_COUNT", false),
    ("PAGE_SIZE", false),
    ("USER_VERSION", false),
];

fn unterminated() -> StudioError {
    StudioError::invalid("The query has an unclosed quote or comment.")
}

/// Splits at the semicolons outside strings, quoted names and comments, keeping the words and
/// symbols of each statement. Segments holding only comments or whitespace are dropped.
fn parse(sql: &str, dialect: Dialect) -> Result<Vec<Statement<'_>>, StudioError> {
    let (offsets, chars): (Vec<usize>, Vec<char>) = sql.char_indices().unzip();
    let at = |index: usize| chars.get(index).copied().unwrap_or('\0');
    let mut statements = Vec::new();
    let mut tokens = Vec::new();
    let mut from = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let line_comment = (c == '-'
            && at(i + 1) == '-'
            && (dialect != Dialect::MySql || i + 2 >= chars.len() || at(i + 2).is_whitespace()))
            || (c == '#' && dialect == Dialect::MySql);
        if line_comment {
            while i < chars.len() && !matches!(chars[i], '\n' | '\r') {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            // MariaDB also runs what is inside `/*M! */`.
            if dialect == Dialect::MySql && (at(i + 2) == '!' || (at(i + 2) == 'M' && at(i + 3) == '!')) {
                return Err(StudioError::invalid("Executable comments are not supported."));
            }
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                if i >= chars.len() {
                    return Err(unterminated());
                }
                if chars[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                } else if dialect == Dialect::Postgres && chars[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if matches!(c, '\'' | '"' | '`') || (c == '[' && dialect == Dialect::Sqlite) {
            let close = if c == '[' { ']' } else { c };
            let escaped_string = i > 0 && matches!(chars[i - 1], 'e' | 'E') && (i < 2 || !is_word(chars[i - 2]));
            let backslashes = match dialect {
                Dialect::MySql => c != '`',
                Dialect::Postgres => c == '\'' && escaped_string,
                Dialect::Sqlite => false,
            };
            let mut text = String::new();
            i += 1;
            loop {
                if i >= chars.len() {
                    return Err(unterminated());
                }
                if backslashes && chars[i] == '\\' {
                    i += 2;
                } else if chars[i] == close && at(i + 1) == close && close != ']' {
                    text.push(close);
                    i += 2;
                } else if chars[i] == close {
                    i += 1;
                    break;
                } else {
                    text.push(chars[i]);
                    i += 1;
                }
            }
            tokens.push(if c == '\'' {
                Token::Literal
            } else {
                Token::Quoted(text.to_ascii_uppercase())
            });
        } else if c == '$' && dialect == Dialect::Postgres && !at(i + 1).is_ascii_digit() {
            let mut end = i + 1;
            while is_word(at(end)) && at(end) != '$' {
                end += 1;
            }
            if at(end) != '$' {
                tokens.push(Token::Symbol('$'));
                i += 1;
                continue;
            }
            let tag: Vec<char> = chars[i..=end].to_vec();
            let body = end + 1;
            let close = (body..chars.len())
                .find(|&start| chars[start..].starts_with(&tag))
                .ok_or_else(unterminated)?;
            i = close + tag.len();
            tokens.push(Token::Literal);
        } else if is_word(c) {
            let start = i;
            while is_word(at(i)) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            tokens.push(Token::Word(word.to_ascii_uppercase()));
        } else if c == ';' && dialect == Dialect::Sqlite && in_trigger_body(&tokens) {
            tokens.push(Token::Symbol(';'));
            i += 1;
        } else if c == ';' {
            if !tokens.is_empty() {
                statements.push(Statement {
                    text: sql[from..offsets[i]].trim(),
                    tokens: std::mem::take(&mut tokens),
                });
            }
            i += 1;
            from = offsets[i - 1] + 1;
        } else {
            if !c.is_whitespace() {
                tokens.push(Token::Symbol(c));
            }
            i += 1;
        }
    }
    if !tokens.is_empty() {
        statements.push(Statement {
            text: sql[from..].trim(),
            tokens,
        });
    }
    Ok(statements)
}

/// Whether a `;` here is inside `CREATE TRIGGER … BEGIN …; END`. As SQLite itself reads it, the
/// statement ends only at the `;` after an `END` that follows one of the body's semicolons.
fn in_trigger_body(tokens: &[Token]) -> bool {
    let is = |index: usize, word: &str| matches!(tokens.get(index), Some(Token::Word(found)) if found == word);
    let temporary = is(1, "TEMP") || is(1, "TEMPORARY");
    is(0, "CREATE")
        && is(1 + usize::from(temporary), "TRIGGER")
        && !matches!(tokens, [.., Token::Symbol(';'), Token::Word(end)] if end == "END")
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The statements to run in order. With `read_only` every one of them must be unable to change
/// anything, so that a script is refused before any of it runs.
pub fn split(sql: &str, dialect: Dialect, read_only: bool) -> Result<Vec<&str>, StudioError> {
    let statements = parse(sql, dialect)?;
    let total = statements.len();
    if total == 0 {
        return Err(StudioError::invalid("Enter a query."));
    }
    if total > MAX_STATEMENTS {
        return Err(StudioError::invalid(format!(
            "Run at most {MAX_STATEMENTS} statements at once; this has {total}."
        )));
    }
    if read_only {
        for (index, statement) in statements.iter().enumerate() {
            check_read_only(&statement.tokens, dialect).map_err(|error| match error {
                StudioError::ReadOnly(message) if total > 1 => {
                    StudioError::read_only(format!("Statement {} of {total}: {message}", index + 1))
                }
                error => error,
            })?;
        }
    } else if leaves_transaction_open(&statements, dialect) {
        return Err(StudioError::invalid(
            "Nothing was run: the transaction is never committed, and each run has its own connection, \
             so its changes would be rolled back. Add COMMIT (or ROLLBACK) to the same run.",
        ));
    }
    Ok(statements.into_iter().map(|statement| statement.text).collect())
}

pub fn check(sql: &str, dialect: Dialect, read_only: bool) -> Result<(), StudioError> {
    split(sql, dialect, read_only).map(drop)
}

fn check_read_only(tokens: &[Token], dialect: Dialect) -> Result<(), StudioError> {
    let first = tokens.iter().find_map(|token| match token {
        Token::Word(word) => Some(word.as_str()),
        _ => None,
    });
    let allowed: &[&str] = match dialect {
        Dialect::Postgres => &["SELECT", "WITH", "SHOW", "EXPLAIN", "VALUES", "TABLE"],
        Dialect::MySql => &[
            "SELECT", "WITH", "SHOW", "EXPLAIN", "DESCRIBE", "DESC", "VALUES", "TABLE",
        ],
        Dialect::Sqlite => &["SELECT", "WITH", "EXPLAIN", "VALUES", "PRAGMA"],
    };
    let Some(first) = first.filter(|word| allowed.contains(word)) else {
        return Err(StudioError::read_only(format!(
            "Read-only mode only runs {} statements.",
            allowed.join(", ")
        )));
    };

    for (index, token) in tokens.iter().enumerate() {
        let (Token::Word(word) | Token::Quoted(word)) = token else {
            continue;
        };
        if UNSAFE_FUNCTIONS.contains(&word.as_str()) {
            return Err(StudioError::read_only(format!(
                "{word} is not allowed in read-only mode."
            )));
        }
        // `U&"…"` spells identifiers in escapes, which would slip past the list above.
        if word == "U" && tokens.get(index + 1) == Some(&Token::Symbol('&')) && dialect == Dialect::Postgres {
            return Err(StudioError::read_only(
                "Unicode escapes are not allowed in read-only mode.",
            ));
        }
        // `SHOW CREATE TABLE` and friends only describe.
        if first != "SHOW"
            && matches!(token, Token::Word(_))
            && WRITE_WORDS.contains(&word.as_str())
            && !names_a_column(&tokens[..index])
        {
            return Err(StudioError::read_only(format!(
                "{word} is not allowed in read-only mode."
            )));
        }
    }

    if first == "PRAGMA" {
        check_pragma(tokens)?;
    }
    Ok(())
}

/// Whether the word after `before` is an alias (`AS call`) or a qualified column (`t.call`).
fn names_a_column(before: &[Token]) -> bool {
    match before {
        [.., Token::Word(word)] => word == "AS",
        // `1.` is a number, not a qualifier.
        [.., Token::Word(table), Token::Symbol('.')] => !table.starts_with(|c: char| c.is_ascii_digit()),
        [.., Token::Quoted(_), Token::Symbol('.')] => true,
        _ => false,
    }
}

/// Whether running these statements in order ends inside a transaction. Every run has its own
/// connection, so whatever such a transaction did would be rolled back without a word.
fn leaves_transaction_open(statements: &[Statement<'_>], dialect: Dialect) -> bool {
    let mut open = false;
    // SQLite's outermost `SAVEPOINT` starts a transaction that its `RELEASE` ends.
    let mut savepoint: Option<&str> = None;
    for statement in statements {
        let words: Vec<&str> = statement
            .tokens
            .iter()
            .filter_map(|token| match token {
                Token::Word(word) | Token::Quoted(word) => Some(word.as_str()),
                _ => None,
            })
            .collect();
        let has = |word: &str| words.contains(&word);
        match words.first().copied().unwrap_or_default() {
            // MySQL's `BEGIN NOT ATOMIC` is a compound statement, not a transaction.
            "BEGIN" if !has("ATOMIC") => open = true,
            "START" if words.get(1) == Some(&"TRANSACTION") => open = true,
            "SET" if dialect == Dialect::MySql && has("AUTOCOMMIT") => {
                open = statement.text.trim_end().ends_with('0') || has("OFF");
            }
            "COMMIT" | "END" | "ABORT" => open = has("CHAIN") && !has("NO"),
            // `ROLLBACK TO` only unwinds to a savepoint.
            "ROLLBACK" if !has("TO") => open = has("CHAIN") && !has("NO"),
            "PREPARE" if words.get(1) == Some(&"TRANSACTION") => open = false,
            "SAVEPOINT" if dialect == Dialect::Sqlite && !open => {
                open = true;
                savepoint = words.get(1).copied();
            }
            "RELEASE" if savepoint.is_some() && words.last().copied() == savepoint => {
                open = false;
                savepoint = None;
            }
            // MySQL commits by itself before changing the schema.
            "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" if dialect == Dialect::MySql && !has("TEMPORARY") => {
                open = false;
            }
            _ => {}
        }
    }
    open
}

fn check_pragma(tokens: &[Token]) -> Result<(), StudioError> {
    let denied = || StudioError::read_only("Read-only mode only runs pragmas that describe the schema.");
    let name_at = if tokens.get(2) == Some(&Token::Symbol('.')) {
        3
    } else {
        1
    };
    let Some(Token::Word(name)) = tokens.get(name_at) else {
        return Err(denied());
    };
    let (_, takes_argument) = READ_PRAGMAS
        .iter()
        .find(|(known, _)| known == name)
        .ok_or_else(denied)?;
    let rest = &tokens[name_at + 1..];
    if rest.contains(&Token::Symbol('=')) || (!rest.is_empty() && !takes_argument) {
        return Err(denied());
    }
    Ok(())
}

// ---- PostgreSQL ------------------------------------------------------------------------------

fn postgres_error(error: tokio_postgres::Error) -> StudioError {
    match error.as_db_error() {
        Some(db) if db.code().code() == "25006" => StudioError::read_only(db.message()),
        Some(db) if db.code().code() == "57014" => StudioError::Timeout("The query ran out of time.".into()),
        Some(db) => StudioError::invalid(db.message()),
        None => StudioError::Unreachable(format!("PostgreSQL: {error}")),
    }
}

/// How long a dropped client's connection may take to finish.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// A client whose connection task is bounded once it is dropped.
struct Postgres {
    client: tokio_postgres::Client,
    _alive: tokio::sync::oneshot::Sender<()>,
}

impl std::ops::Deref for Postgres {
    type Target = tokio_postgres::Client;

    fn deref(&self) -> &Self::Target {
        &self.client
    }
}

async fn postgres(target: &DbTarget, limits: Limits) -> Result<Postgres, StudioError> {
    let user = target.user.as_deref().unwrap_or("postgres");
    let mut config = tokio_postgres::Config::new();
    config
        .host(&target.host)
        .port(target.port)
        .user(user)
        .dbname(target.database.as_deref().unwrap_or(user))
        .connect_timeout(limits.timeout);
    if let Some(password) = &target.password {
        config.password(password);
    }
    let (client, connection) = config
        .connect(NoTls)
        .await
        .map_err(|error| StudioError::Unreachable(format!("Could not connect to PostgreSQL: {}", detail(&error))))?;
    let (client_alive, client_gone) = tokio::sync::oneshot::channel::<()>();
    // Ends by itself once the client is dropped, unless it is still owed a reply: a server that
    // never sends one would keep the task and its socket for good.
    tokio::spawn(async move {
        tokio::select! {
            _ = connection => {}
            () = async {
                let _ = client_gone.await;
                tokio::time::sleep(CLOSE_WAIT).await;
            } => {}
        }
    });
    let client = Postgres {
        client,
        _alive: client_alive,
    };
    client
        .batch_execute(&format!("SET statement_timeout = {}", limits.timeout.as_millis()))
        .await
        .map_err(postgres_error)?;
    Ok(client)
}

fn detail(error: &tokio_postgres::Error) -> String {
    error
        .as_db_error()
        .map(|db| db.message().to_string())
        .or_else(|| std::error::Error::source(error).map(ToString::to_string))
        .unwrap_or_else(|| error.to_string())
}

/// A text-format value as the JSON type its column calls for.
fn postgres_value(text: &str, kind: &Type) -> Value {
    let parsed = match *kind {
        Type::BOOL => Some(Value::Bool(text == "t")),
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID => text.parse().ok().map(super::integer),
        Type::FLOAT4 | Type::FLOAT8 => text.parse().ok().map(super::float),
        Type::JSON | Type::JSONB => Some(super::json_text(text)),
        _ => None,
    };
    parsed.unwrap_or_else(|| text.into())
}

pub(super) async fn postgres_query(
    target: &DbTarget,
    sql: &str,
    read_only: bool,
    limits: Limits,
    script: &mut Script,
) -> Result<Output, StudioError> {
    let statements = split(sql, Dialect::Postgres, read_only)?;
    let client = postgres(target, limits).await?;
    if read_only {
        client.batch_execute("BEGIN READ ONLY").await.map_err(postgres_error)?;
    }
    script.expect(statements.len());
    let ran = async {
        for statement in statements {
            let last = script.start_next();
            script.record(postgres_statement(&client, statement, limits, last).await?);
        }
        Ok(())
    }
    .await;
    if read_only {
        // Dropping an open transaction makes the server log an unexpected EOF. A truncated result is
        // still draining, so stop waiting then: the ROLLBACK is already queued and is sent anyway.
        let _ = tokio::time::timeout(ROLLBACK_WAIT, client.batch_execute("ROLLBACK")).await;
    }
    ran.map(|()| script.finish())
}

async fn postgres_statement(
    client: &tokio_postgres::Client,
    sql: &str,
    limits: Limits,
    last: bool,
) -> Result<Output, StudioError> {
    // Preparing makes the server itself refuse a second statement, and names the column types.
    let statement = client.prepare(sql).await.map_err(postgres_error)?;
    let kinds: Vec<Type> = statement
        .columns()
        .iter()
        .map(|column| column.type_().clone())
        .collect();
    let columns: Vec<String> = statement
        .columns()
        .iter()
        .map(|column| column.name().to_string())
        .collect();

    let mut messages = pin!(client.simple_query_raw(sql).await.map_err(postgres_error)?);
    let mut rows = Rows::new(limits);
    let mut affected = None;
    while let Some(message) = messages.next().await {
        match message.map_err(postgres_error)? {
            SimpleQueryMessage::Row(row) => {
                let cells = kinds
                    .iter()
                    .enumerate()
                    .map(|(i, kind)| row.get(i).map_or(Value::Null, |text| postgres_value(text, kind)))
                    .collect();
                // Before the last statement, read on: a later error must still stop the script.
                if !rows.push_until_full(cells) && last {
                    break;
                }
            }
            SimpleQueryMessage::CommandComplete(count) if columns.is_empty() => affected = Some(count),
            _ => {}
        }
    }
    let mut output = rows.into_output(columns);
    output.affected_rows = affected;
    Ok(output)
}

/// `%pattern%` with the wildcards a user typed taken literally.
pub(super) fn like(pattern: &str) -> String {
    let escaped = pattern.replace('!', "!!").replace('%', "!%").replace('_', "!_");
    format!("%{escaped}%")
}

pub(super) async fn postgres_schema(
    target: &DbTarget,
    request: &SchemaRequest,
    limits: Limits,
) -> Result<Listing, StudioError> {
    let offset = request.offset()?;
    let client = postgres(target, limits).await?;
    let found = client
        .query(
            "SELECT n.nspname::text, c.relname::text, c.relkind::text, c.reltuples::float8 \
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') \
             AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_' \
             AND c.relname ILIKE $1 ESCAPE '!' \
             ORDER BY 1, 2 LIMIT $2 OFFSET $3",
            &[
                &like(request.pattern()),
                &(request.page_size() as i64 + 1),
                &(offset as i64),
            ],
        )
        .await
        .map_err(postgres_error)?;
    let items = found
        .iter()
        .map(|row| {
            let kind: String = row.get(2);
            // Negative until the table is first analyzed.
            let estimate: f64 = row.get(3);
            let view = matches!(kind.as_str(), "v" | "m");
            SchemaItem {
                schema: Some(row.get(0)),
                name: row.get(1),
                row_count: (!view && estimate >= 0.0).then_some(estimate as i64),
                kind: if view { "view" } else { "table" }.into(),
            }
        })
        .collect();
    let databases = client
        .query(
            "SELECT datname::text FROM pg_database WHERE datistemplate = false ORDER BY datname",
            &[],
        )
        .await
        .map(|rows| rows.iter().map(|row| row.get(0)).collect())
        .unwrap_or_default();
    Ok(super::page(items, offset, request.page_size(), databases))
}

// ---- MySQL and MariaDB -----------------------------------------------------------------------

const UNSUPPORTED_PREPARE: u16 = 1295;

/// The charset number MySQL gives columns of raw bytes.
const BINARY_CHARSET: u16 = 63;

fn mysql_error(error: mysql_async::Error) -> StudioError {
    match error {
        mysql_async::Error::Server(server) => match server.code {
            1792 => StudioError::read_only(server.message),
            1969 | 3024 => StudioError::Timeout("The query ran out of time.".into()),
            _ => StudioError::invalid(server.message),
        },
        other => StudioError::Unreachable(format!("MySQL: {other}")),
    }
}

async fn mysql(target: &DbTarget, limits: Limits) -> Result<mysql_async::Conn, StudioError> {
    let options = mysql_async::OptsBuilder::default()
        .ip_or_hostname(target.host.clone())
        .tcp_port(target.port)
        .user(Some(target.user.clone().unwrap_or_else(|| "root".into())))
        .pass(target.password.clone())
        .db_name(target.database.clone())
        // The server's socket path is inside its container.
        .prefer_socket(false);
    let mut conn = mysql_async::Conn::new(options)
        .await
        .map_err(|error| StudioError::Unreachable(format!("Could not connect to MySQL: {error}")))?;
    let deadline = if target.engine == DbEngine::MariaDb {
        format!("SET SESSION max_statement_time = {}", limits.timeout.as_secs())
    } else {
        format!("SET SESSION max_execution_time = {}", limits.timeout.as_millis())
    };
    // Older servers lack the variable; the caller's own timeout still applies.
    let _ = conn.query_drop(deadline).await;
    Ok(conn)
}

pub fn mysql_value(value: mysql_async::Value, column: &mysql_async::Column) -> Value {
    use mysql_async::Value as Sql;
    match value {
        Sql::NULL => Value::Null,
        Sql::Int(n) => super::integer(n),
        Sql::UInt(n) => super::unsigned(n),
        // The shortest text of the single, so that 0.1 does not widen to 0.10000000149011612.
        Sql::Float(n) => super::float(n.to_string().parse().unwrap_or_else(|_| f64::from(n))),
        Sql::Double(n) => super::float(n),
        Sql::Bytes(raw) => match column.column_type() {
            ColumnType::MYSQL_TYPE_JSON => {
                std::str::from_utf8(&raw).map_or_else(|_| super::bytes(&raw), super::json_text)
            }
            ColumnType::MYSQL_TYPE_BIT => format!("\\x{}", hex::encode(raw)).into(),
            ColumnType::MYSQL_TYPE_BLOB if column.character_set() == BINARY_CHARSET => {
                format!("\\x{}", hex::encode(raw)).into()
            }
            _ => super::bytes(&raw),
        },
        Sql::Date(year, month, day, hour, minute, second, micros) => {
            let mut text = format!("{year:04}-{month:02}-{day:02}");
            if column.column_type() != ColumnType::MYSQL_TYPE_DATE {
                text.push_str(&format!(" {hour:02}:{minute:02}:{second:02}"));
                if micros > 0 {
                    text.push_str(&format!(".{micros:06}"));
                }
            }
            text.into()
        }
        Sql::Time(negative, days, hours, minutes, seconds, micros) => {
            let sign = if negative { "-" } else { "" };
            let hours = u32::from(hours) + days * 24;
            let mut text = format!("{sign}{hours:02}:{minutes:02}:{seconds:02}");
            if micros > 0 {
                text.push_str(&format!(".{micros:06}"));
            }
            text.into()
        }
    }
}

pub(super) async fn mysql_query(
    target: &DbTarget,
    sql: &str,
    read_only: bool,
    limits: Limits,
    script: &mut Script,
) -> Result<Output, StudioError> {
    let statements = split(sql, Dialect::MySql, read_only)?;
    let mut conn = mysql(target, limits).await?;
    if read_only {
        conn.query_drop("SET SESSION TRANSACTION READ ONLY")
            .await
            .map_err(mysql_error)?;
    }
    script.expect(statements.len());
    for statement in statements {
        let last = script.start_next();
        script.record(mysql_statement(&mut conn, statement, limits, last).await?);
    }
    Ok(script.finish())
}

async fn mysql_statement(
    conn: &mut mysql_async::Conn,
    sql: &str,
    limits: Limits,
    last: bool,
) -> Result<Output, StudioError> {
    // The prepared protocol takes a single statement.
    let mut result = match conn.exec_iter(sql, ()).await {
        // MySQL cannot prepare trigger and routine DDL. It returns no rows, and the text protocol
        // still takes one statement only, as this connection never asks for more.
        Err(mysql_async::Error::Server(error)) if error.code == UNSUPPORTED_PREPARE => {
            conn.query_drop(sql).await.map_err(mysql_error)?;
            return Ok(Output {
                affected_rows: Some(conn.affected_rows()),
                ..Output::default()
            });
        }
        result => result.map_err(mysql_error)?,
    };
    let described = result.columns();
    let described = described.as_deref().unwrap_or_default();
    let columns: Vec<String> = described.iter().map(|column| column.name_str().into_owned()).collect();
    let mut rows = Rows::new(limits);
    while let Some(row) = result.next().await.map_err(mysql_error)? {
        let cells = row
            .unwrap()
            .into_iter()
            .zip(described)
            .map(|(value, column)| mysql_value(value, column))
            .collect();
        if !rows.push_until_full(cells) && last {
            break;
        }
    }
    let affected = columns.is_empty().then(|| result.affected_rows());
    let mut output = rows.into_output(columns);
    output.affected_rows = affected;
    Ok(output)
}

pub(super) async fn mysql_schema(
    target: &DbTarget,
    request: &SchemaRequest,
    limits: Limits,
) -> Result<Listing, StudioError> {
    let offset = request.offset()?;
    let mut conn = mysql(target, limits).await?;
    // MySQL 8 caches row counts for a day. MariaDB has no such variable and always reads them live.
    let _ = conn.query_drop("SET SESSION information_schema_stats_expiry = 0").await;
    let found: Vec<(String, String, String, Option<u64>)> = conn
        .exec(
            "SELECT table_schema, table_name, table_type, table_rows FROM information_schema.tables \
             WHERE (DATABASE() IS NULL AND table_schema NOT IN \
             ('mysql', 'information_schema', 'performance_schema', 'sys') OR table_schema = DATABASE()) \
             AND table_name LIKE ? ESCAPE '!' ORDER BY 1, 2 LIMIT ? OFFSET ?",
            (like(request.pattern()), request.page_size() as u64 + 1, offset),
        )
        .await
        .map_err(mysql_error)?;
    let items = found
        .into_iter()
        .map(|(schema, name, kind, estimate)| {
            let view = kind.contains("VIEW");
            SchemaItem {
                name,
                schema: Some(schema),
                row_count: estimate.filter(|_| !view).and_then(|n| i64::try_from(n).ok()),
                kind: if view { "view" } else { "table" }.into(),
            }
        })
        .collect();
    let databases = conn.query("SHOW DATABASES").await.unwrap_or_default();
    Ok(super::page(items, offset, request.page_size(), databases))
}
