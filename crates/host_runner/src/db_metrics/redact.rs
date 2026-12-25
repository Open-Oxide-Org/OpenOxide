//! Query text carries the values it was run with. Everything is stripped of them here, before it
//! leaves the host, and text that cannot be read with certainty is withheld altogether.

use serde_json::{Map, Value};

use crate::db_studio::sql::Dialect;

pub const WITHHELD: &str = "<redacted>";
const MAX_TEXT: usize = 2048;
const MAX_ITEMS: usize = 3;
const MAX_DEPTH: usize = 8;

/// SQL with every string and number literal replaced by `?` and comments removed.
pub fn sql(text: &str, dialect: Dialect) -> String {
    match strip(text, dialect) {
        Some(clean) if !names_a_secret(&clean) => shorten(clean.trim()),
        _ => WITHHELD.into(),
    }
}

/// Statements that define a role's password are withheld whole.
fn names_a_secret(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    let words: Vec<&str> = upper.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').collect();
    let has = |word: &str| words.contains(&word);
    has("IDENTIFIED") || (has("PASSWORD") && (has("CREATE") || has("ALTER")) && (has("ROLE") || has("USER")))
}

fn strip(text: &str, dialect: Dialect) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let at = |index: usize| chars.get(index).copied().unwrap_or('\0');
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '-' && at(i + 1) == '-' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                if i >= chars.len() {
                    return None;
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
        // SQLite takes a double-quoted word that names no column as a string.
        } else if c == '\'' || (c == '"' && dialect == Dialect::Sqlite) {
            // `E'…'` honours backslashes; the prefix goes with the literal.
            let prefix = i
                .checked_sub(1)
                .map(at)
                .filter(|p| matches!(p, 'e' | 'E' | 'x' | 'X' | 'b' | 'B' | 'n' | 'N'))
                .filter(|_| i < 2 || !is_word(at(i - 2)));
            if prefix.is_some() {
                out.pop();
            }
            let backslashes = matches!(prefix, Some('e' | 'E')) || dialect == Dialect::MySql;
            i += 1;
            loop {
                if i >= chars.len() {
                    return None;
                }
                // An escaped character or a doubled quote does not end the literal.
                if (backslashes && chars[i] == '\\') || (chars[i] == c && at(i + 1) == c) {
                    i += 2;
                } else if chars[i] == c {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push('?');
        } else if matches!(c, '"' | '`') || (c == '[' && dialect == Dialect::Sqlite) {
            let close = if c == '[' { ']' } else { c };
            let end = (i + 1..chars.len()).find(|&n| chars[n] == close)?;
            out.extend(&chars[i..=end]);
            i = end + 1;
        } else if c == '$' && dialect == Dialect::Postgres && !at(i + 1).is_ascii_digit() {
            let mut end = i + 1;
            while at(end) != '$' && is_word(at(end)) {
                end += 1;
            }
            if at(end) != '$' {
                out.push(c);
                i += 1;
                continue;
            }
            let tag = &chars[i..=end];
            let close = (end + 1..chars.len()).find(|&start| chars[start..].starts_with(tag))?;
            i = close + tag.len();
            out.push('?');
        } else if c.is_ascii_digit() || (c == '.' && at(i + 1).is_ascii_digit()) {
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || matches!(chars[i], '.' | '_')
                    || (matches!(chars[i], '+' | '-') && matches!(chars[i - 1], 'e' | 'E')))
            {
                i += 1;
            }
            out.push('?');
        } else if is_word(c) {
            // Whole words, so digits inside a name or a `$1` placeholder stay.
            while i < chars.len() && is_word(chars[i]) {
                out.push(chars[i]);
                i += 1;
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    Some(out)
}

/// A Redis command keeps its name and first key; every other argument is replaced.
pub fn redis(words: &[String]) -> String {
    let Some((command, rest)) = words.split_first() else {
        return String::new();
    };
    let command = command.to_ascii_uppercase();
    let keeps_nothing = matches!(
        command.as_str(),
        "AUTH"
            | "HELLO"
            | "ACL"
            | "CONFIG"
            | "MIGRATE"
            | "EVAL"
            | "EVALSHA"
            | "EVAL_RO"
            | "FCALL"
            | "FUNCTION"
            | "SCRIPT"
            | "ECHO"
            | "PING"
    );
    let keys = usize::from(!keeps_nothing);
    let mut out = vec![command];
    for (index, argument) in rest.iter().enumerate().take(16) {
        out.push(if index < keys { argument.clone() } else { "?".into() });
    }
    if rest.len() > 16 {
        out.push("…".into());
    }
    shorten(&out.join(" "))
}

/// A MongoDB command: the shape and field names, with every value replaced.
pub fn mongo(command: &Value) -> String {
    const NAMES_A_COLLECTION: [&str; 10] = [
        "find",
        "insert",
        "update",
        "delete",
        "aggregate",
        "count",
        "distinct",
        "findAndModify",
        "createIndexes",
        "collection",
    ];
    const NOISE: [&str; 7] = [
        "lsid",
        "$clusterTime",
        "$db",
        "$readPreference",
        "signature",
        "txnNumber",
        "apiVersion",
    ];
    let Some(command) = command.as_object() else {
        return String::new();
    };
    let clean: Map<String, Value> = command
        .iter()
        .filter(|(key, _)| !NOISE.contains(&key.as_str()))
        .map(|(key, value)| {
            let value = match value {
                Value::String(name) if NAMES_A_COLLECTION.contains(&key.as_str()) => name.clone().into(),
                other => values(other, 0),
            };
            (key.clone(), value)
        })
        .collect();
    shorten(&Value::Object(clean).to_string())
}

fn values(value: &Value, depth: usize) -> Value {
    match value {
        _ if depth >= MAX_DEPTH => "?".into(),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), values(value, depth + 1)))
                .collect(),
        ),
        Value::Array(items) => {
            let mut kept: Vec<Value> = items
                .iter()
                .take(MAX_ITEMS)
                .map(|item| values(item, depth + 1))
                .collect();
            if items.len() > MAX_ITEMS {
                kept.push("…".into());
            }
            kept.into()
        }
        Value::Null => Value::Null,
        _ => "?".into(),
    }
}

fn shorten(text: &str) -> String {
    if text.len() <= MAX_TEXT {
        return text.to_string();
    }
    let mut end = MAX_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}
