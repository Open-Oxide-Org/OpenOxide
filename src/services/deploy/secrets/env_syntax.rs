//! How one `.env` line or value is spelled.

/// One `.env` line that `EnvFile::parse` reads back as exactly `value`.
pub(super) fn env_line(key: &str, value: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./:@-".contains(c);
    if value.chars().all(plain) && !value.contains("-----BEGIN") {
        return format!("{key}={value}");
    }
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("{key}=\"{escaped}\"")
}

pub(super) enum Read {
    /// The value and how many further lines it used.
    Value(String, usize),
    Unclosed,
}

/// Reads up to the closing quote, which is followed by nothing but a comment. A value whose first
/// line already holds another quote stays on that line.
pub(super) fn quoted(quote: char, first: &str, rest: &[&str]) -> Read {
    if let Some(end) = closing_quote(quote, first) {
        return Read::Value(first[..end].to_string(), 0);
    }
    let line = first.trim_end();
    // `'C:\'`: the last quote reads as escaped, yet the next line starts a new variable.
    let next_is_variable = rest
        .first()
        .and_then(|line| line.split_once('='))
        .is_some_and(|(key, _)| is_env_name(key.trim()));
    if let Some(inner) = line.strip_suffix(quote)
        && (rest.is_empty() || next_is_variable)
    {
        return Read::Value(inner.to_string(), 0);
    }
    if quotes(quote, line).next().is_some() {
        // Not one quoted value, so it is taken as typed.
        let typed = format!("{quote}{first}");
        return Read::Value(unquoted(&typed).to_string(), 0);
    }
    let mut value = first.to_string();
    for (index, line) in rest.iter().enumerate() {
        value.push('\n');
        if let Some(end) = closing_quote(quote, line) {
            value.push_str(&line[..end]);
            return Read::Value(value, index + 1);
        }
        value.push_str(line);
    }
    Read::Unclosed
}

/// Positions of `quote` that no backslash escapes.
fn quotes(quote: char, line: &str) -> impl Iterator<Item = usize> {
    let mut escaped = false;
    line.char_indices().filter_map(move |(at, c)| {
        let found = c == quote && !escaped;
        escaped = c == '\\' && !escaped;
        found.then_some(at)
    })
}

fn closing_quote(quote: char, line: &str) -> Option<usize> {
    quotes(quote, line).find(|at| {
        let after = &line[at + 1..];
        let trimmed = after.trim_start();
        trimmed.is_empty() || (trimmed.len() < after.len() && trimmed.starts_with('#'))
    })
}

pub(super) fn pem(first: &str, rest: &[&str]) -> Read {
    let Some(end) = rest.iter().position(|line| line.contains("-----END")) else {
        return Read::Unclosed;
    };
    let mut value = first.trim_end().to_string();
    for line in &rest[..=end] {
        value.push('\n');
        value.push_str(line.trim_end());
    }
    Read::Value(value, end + 1)
}

pub(super) fn unquoted(value: &str) -> &str {
    let comment = value.find(" #").into_iter().chain(value.find("\t#")).min();
    value[..comment.unwrap_or(value.len())].trim_end()
}

/// `\n`, `\r`, `\t`, `\"` and `\\`; any other backslash stays as typed.
pub(super) fn unescape_double(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(escaped @ ('"' | '\\')) => out.push(escaped),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

pub(super) fn is_env_name(key: &str) -> bool {
    key.len() <= 128
        && key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}
