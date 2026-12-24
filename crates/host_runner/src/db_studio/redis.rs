//! Redis: queries are command lines, e.g. `HGETALL user:1`, one command each.

use redis::aio::MultiplexedConnection;
use redis::{AsyncConnectionConfig, Client, ConnectionAddr, IntoConnectionInfo, RedisConnectionInfo, Value as Reply};
use serde_json::Value;

use super::script::Script;
use super::sql::MAX_STATEMENTS;
use super::{DbTarget, Limits, Listing, Output, REDIS_DATABASES, Rows, SchemaItem, SchemaRequest, StudioError};

/// Commands that neither write nor block.
const READ_COMMANDS: [&str; 62] = [
    "BITCOUNT",
    "BITPOS",
    "DBSIZE",
    "DUMP",
    "ECHO",
    "EXISTS",
    "EXPIRETIME",
    "GEODIST",
    "GEOHASH",
    "GEOPOS",
    "GEOSEARCH",
    "GET",
    "GETBIT",
    "GETRANGE",
    "HEXISTS",
    "HGET",
    "HGETALL",
    "HKEYS",
    "HLEN",
    "HMGET",
    "HRANDFIELD",
    "HSCAN",
    "HSTRLEN",
    "HVALS",
    "INFO",
    "LINDEX",
    "LLEN",
    "LPOS",
    "LRANGE",
    "MGET",
    "PEXPIRETIME",
    "PING",
    "PTTL",
    "RANDOMKEY",
    "SCAN",
    "SCARD",
    "SDIFF",
    "SINTER",
    "SISMEMBER",
    "SMEMBERS",
    "SMISMEMBER",
    "SRANDMEMBER",
    "SSCAN",
    "STRLEN",
    "SUNION",
    "TIME",
    "TTL",
    "TYPE",
    "XINFO",
    "XLEN",
    "XRANGE",
    "XREVRANGE",
    "ZCARD",
    "ZCOUNT",
    "ZMSCORE",
    "ZRANGE",
    "ZRANK",
    "ZREVRANGE",
    "ZREVRANK",
    "ZSCAN",
    "ZSCORE",
    "ZRANGEBYSCORE",
];

/// Read-only subcommands of commands whose other forms write.
const READ_SUBCOMMANDS: [(&str, &[&str]); 2] = [
    ("MEMORY", &["USAGE", "STATS"]),
    ("OBJECT", &["ENCODING", "FREQ", "IDLETIME", "REFCOUNT"]),
];

/// One command of a query: its words, and the text they were read from.
#[derive(Debug, PartialEq)]
pub struct Command<'a> {
    pub words: Vec<Vec<u8>>,
    pub text: &'a str,
}

impl Command<'_> {
    fn name(&self) -> String {
        String::from_utf8_lossy(&self.words[0]).to_ascii_uppercase()
    }

    fn only_reads(&self) -> bool {
        let command = self.name();
        READ_COMMANDS.contains(&command.as_str())
            || READ_SUBCOMMANDS.iter().any(|(name, subcommands)| {
                *name == command
                    && self.words.get(1).is_some_and(|sub| {
                        subcommands
                            .iter()
                            .any(|known| sub.eq_ignore_ascii_case(known.as_bytes()))
                    })
            })
    }
}

/// Reads words as `redis-cli` does: quotes group, backslashes escape inside them only, and `#` is
/// an ordinary character. A newline outside quotes ends the command.
fn tokenize(text: &str) -> Result<Vec<Command<'_>>, StudioError> {
    let unclosed = || StudioError::invalid("The command has an unclosed quote.");
    let bytes = text.as_bytes();
    let blank = |byte: u8| byte.is_ascii_whitespace();
    let mut commands = Vec::new();
    let mut words: Vec<Vec<u8>> = Vec::new();
    let (mut from, mut to, mut i) = (0, 0, 0);
    while i <= bytes.len() {
        match bytes.get(i) {
            None | Some(b'\n') => {
                if !words.is_empty() {
                    commands.push(Command {
                        words: std::mem::take(&mut words),
                        text: &text[from..to],
                    });
                }
                i += 1;
                continue;
            }
            Some(&byte) if blank(byte) => {
                i += 1;
                continue;
            }
            Some(_) => {}
        }
        if words.is_empty() {
            from = i;
        }
        let mut word = Vec::new();
        while let Some(&byte) = bytes.get(i).filter(|&&byte| !blank(byte)) {
            i += 1;
            if !matches!(byte, b'"' | b'\'') {
                word.push(byte);
                continue;
            }
            loop {
                let next = *bytes.get(i).ok_or_else(unclosed)?;
                i += 1;
                if next == byte {
                    break;
                }
                let escapes = next == b'\\' && bytes.get(i).is_some_and(|&c| byte == b'"' || c == b'\'');
                if !escapes {
                    word.push(next);
                    continue;
                }
                let escaped = bytes[i];
                i += 1;
                let hex = bytes
                    .get(i..i + 2)
                    .filter(|_| escaped == b'x')
                    .and_then(|digits| hex::decode(digits).ok());
                if let Some(decoded) = hex {
                    word.extend(decoded);
                    i += 2;
                    continue;
                }
                word.push(match escaped {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 0x08,
                    b'a' => 0x07,
                    other => other,
                });
            }
            if bytes.get(i).is_some_and(|&byte| !blank(byte)) {
                return Err(StudioError::invalid("A closing quote must be followed by a space."));
            }
        }
        words.push(word);
        to = i;
    }
    Ok(commands)
}

/// The commands to run in order. With `read_only` every one of them must be unable to write, so
/// that a query is refused before any of it runs.
pub fn parse(text: &str, read_only: bool) -> Result<Vec<Command<'_>>, StudioError> {
    let commands = tokenize(text)?;
    let total = commands.len();
    if total == 0 {
        return Err(StudioError::invalid("Enter a command."));
    }
    if total > MAX_STATEMENTS {
        return Err(StudioError::invalid(format!(
            "Run at most {MAX_STATEMENTS} commands at once; this has {total}."
        )));
    }
    if read_only && let Some(refused) = commands.iter().find(|command| !command.only_reads()) {
        return Err(StudioError::read_only(format!(
            "{} is not allowed in read-only mode.",
            refused.name()
        )));
    }
    Ok(commands)
}

fn redis_error(error: redis::RedisError) -> StudioError {
    if error.is_timeout() {
        StudioError::Timeout("The command ran out of time.".into())
    } else if error.is_io_error() || error.kind() == redis::ErrorKind::AuthenticationFailed {
        StudioError::Unreachable(format!("Redis: {error}"))
    } else {
        StudioError::invalid(error.to_string())
    }
}

async fn connect(target: &DbTarget, limits: Limits) -> Result<MultiplexedConnection, StudioError> {
    let mut settings = RedisConnectionInfo::default();
    if let Some(password) = &target.password {
        settings = settings.set_password(password);
    }
    if let Some(index) = target.database.as_deref().and_then(|name| name.parse().ok()) {
        settings = settings.set_db(index);
    }
    let info = ConnectionAddr::Tcp(target.host.clone(), target.port)
        .into_connection_info()
        .map_err(redis_error)?
        .set_redis_settings(settings);
    Client::open(info)
        .map_err(redis_error)?
        // The client's own default gives up on a reply after half a second.
        .get_multiplexed_async_connection_with_config(
            &AsyncConnectionConfig::new().set_response_timeout(Some(limits.timeout)),
        )
        .await
        .map_err(|error| StudioError::Unreachable(format!("Could not connect to Redis: {error}")))
}

fn json(reply: Reply) -> Value {
    match reply {
        Reply::Nil => Value::Null,
        Reply::Int(n) => super::integer(n),
        Reply::BulkString(raw) => super::bytes(&raw),
        Reply::Array(items) | Reply::Set(items) => Value::Array(items.into_iter().map(json).collect()),
        Reply::SimpleString(text) => text.into(),
        Reply::Okay => "OK".into(),
        Reply::Map(pairs) => Value::Object(
            pairs
                .into_iter()
                .map(|(key, value)| (text(json(key)), json(value)))
                .collect(),
        ),
        Reply::Double(n) => super::float(n),
        Reply::Boolean(flag) => flag.into(),
        other => format!("{other:?}").into(),
    }
}

fn text(value: Value) -> String {
    match value {
        Value::String(text) => text,
        other => other.to_string(),
    }
}

/// Lays a reply out as a table: pairs as two columns, a scan page as its items plus the next cursor.
fn table(command: &Command, reply: Value, limits: Limits) -> Output {
    let name = command.name();
    let mut notice = None;
    let mut reply = reply;
    if matches!(name.as_str(), "SCAN" | "HSCAN" | "SSCAN" | "ZSCAN")
        && let Value::Array(parts) = &reply
        && let [cursor, items] = parts.as_slice()
    {
        notice = Some(format!("Next cursor: {}", text(cursor.clone())));
        reply = items.clone();
    }
    let with_scores = command
        .words
        .iter()
        .any(|word| word.eq_ignore_ascii_case(b"WITHSCORES"));
    let pair_columns = match name.as_str() {
        "HGETALL" | "HSCAN" => Some(["field", "value"]),
        "ZSCAN" => Some(["member", "score"]),
        _ if with_scores => Some(["member", "score"]),
        _ => None,
    };

    let mut rows = Rows::new(limits);
    let items = match reply {
        Value::Array(items) => items,
        other => vec![other],
    };
    let columns: Vec<String> = match pair_columns {
        Some(columns) => {
            for pair in items.chunks(2) {
                if !rows.push(pair.to_vec()) {
                    break;
                }
            }
            columns.map(String::from).into()
        }
        None => {
            for item in items {
                if !rows.push(vec![item]) {
                    break;
                }
            }
            vec!["value".into()]
        }
    };
    let mut output = rows.into_output(columns);
    output.notice = notice;
    output
}

async fn send(connection: &mut MultiplexedConnection, command: &Command<'_>) -> Result<Value, StudioError> {
    let mut request = redis::Cmd::new();
    for word in &command.words {
        request.arg(word.as_slice());
    }
    let reply: Reply = request.query_async(connection).await.map_err(redis_error)?;
    Ok(json(reply))
}

/// A single command is laid out by its reply; several get a row each, with the command beside it.
pub(super) async fn query(
    target: &DbTarget,
    text: &str,
    read_only: bool,
    limits: Limits,
    script: &mut Script,
) -> Result<Output, StudioError> {
    let commands = parse(text, read_only)?;
    let mut connection = connect(target, limits).await?;
    if let [command] = commands.as_slice() {
        let reply = send(&mut connection, command).await?;
        return Ok(table(command, reply, limits));
    }
    script.expect(commands.len());
    let mut rows = Rows::new(limits);
    for command in &commands {
        script.start_next();
        let reply = send(&mut connection, command).await?;
        // Every command still runs when the table is full.
        rows.push_until_full(vec![command.text.into(), reply]);
    }
    let mut output = rows.into_output(vec!["command".into(), "result".into()]);
    output.notice = Some(format!("Executed {} commands.", commands.len()));
    Ok(output)
}

/// Keys, scanned from `cursor`. A pattern without glob characters matches anywhere in the name.
pub(super) async fn schema(target: &DbTarget, request: &SchemaRequest, limits: Limits) -> Result<Listing, StudioError> {
    let mut cursor = request.offset()?;
    let pattern = match request.pattern() {
        "" => "*".to_string(),
        glob if glob.contains(['*', '?', '[']) => glob.to_string(),
        part => format!("*{part}*"),
    };
    let mut connection = connect(target, limits).await?;
    let mut keys: Vec<Vec<u8>> = Vec::new();
    // A selective pattern can return many empty batches; the client continues from the cursor.
    for _ in 0..100 {
        let (next, batch): (u64, Vec<Vec<u8>>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(&pattern)
            .arg("COUNT")
            .arg(request.page_size())
            .query_async(&mut connection)
            .await
            .map_err(redis_error)?;
        cursor = next;
        keys.extend(batch);
        if cursor == 0 || keys.len() >= request.page_size() {
            break;
        }
    }

    let mut types = redis::pipe();
    for key in &keys {
        types.cmd("TYPE").arg(key);
    }
    let types: Vec<String> = if keys.is_empty() {
        Vec::new()
    } else {
        types.query_async(&mut connection).await.map_err(redis_error)?
    };
    let items = keys
        .into_iter()
        .zip(types)
        .map(|(key, kind)| SchemaItem {
            name: text(super::bytes(&key)),
            schema: None,
            row_count: None,
            kind,
        })
        .collect();
    // Managed servers often disable CONFIG.
    let count = redis::cmd("CONFIG")
        .arg("GET")
        .arg("databases")
        .query_async::<Vec<String>>(&mut connection)
        .await
        .ok()
        .and_then(|reply| reply.get(1)?.parse().ok())
        .unwrap_or(REDIS_DATABASES);
    Ok(Listing {
        items,
        cursor: (cursor != 0).then(|| cursor.to_string()),
        databases: (0..count).map(|index| index.to_string()).collect(),
    })
}
