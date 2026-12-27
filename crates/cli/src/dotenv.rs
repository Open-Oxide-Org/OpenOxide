//! `.env` text, following the panel's reader so `env pull` and `env push` round-trip.

use std::collections::BTreeMap;

use crate::error::{Error, Result};

/// Errors name the line, never its content.
pub fn parse(text: &str) -> Result<BTreeMap<String, String>> {
    let lines: Vec<&str> = text.strip_prefix('\u{feff}').unwrap_or(text).lines().collect();
    let mut variables = BTreeMap::new();
    let mut next = 0;
    while let Some(line) = lines.get(next) {
        next += 1;
        let number = next;
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.strip_prefix("export ").unwrap_or(line).split_once('=') else {
            return Err(Error::usage(format!("Line {number} is not KEY=VALUE.")));
        };
        let key = key.trim();
        if !is_name(key) {
            return Err(Error::usage(format!("Line {number} has no valid variable name.")));
        }
        let value = value.trim_start();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let mut body = value[1..].to_string();
                let end = loop {
                    if let Some(end) = closing_quote(quote, &body) {
                        break end;
                    }
                    let Some(more) = lines.get(next) else {
                        return Err(Error::usage(format!("The quote on line {number} is never closed.")));
                    };
                    next += 1;
                    body.push('\n');
                    body.push_str(more);
                };
                body.truncate(end);
                match quote {
                    '"' => unescape(&body),
                    _ => body.replace("\\'", "'"),
                }
            }
            _ if value.contains("-----BEGIN") && !value.contains("-----END") => {
                let mut block = value.trim_end().to_string();
                loop {
                    let Some(more) = lines.get(next) else {
                        return Err(Error::usage(format!("The PEM block on line {number} never ends.")));
                    };
                    next += 1;
                    block.push('\n');
                    block.push_str(more.trim_end());
                    if more.contains("-----END") {
                        break block;
                    }
                }
            }
            _ => {
                let comment = value.find(" #").into_iter().chain(value.find("\t#")).min();
                value[..comment.unwrap_or(value.len())].trim_end().to_string()
            }
        };
        variables.insert(key.to_string(), value);
    }
    Ok(variables)
}

pub fn render(variables: &BTreeMap<String, String>) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./:@-".contains(c);
    variables
        .iter()
        .map(|(key, value)| {
            if value.chars().all(plain) && !value.contains("-----BEGIN") {
                return format!("{key}={value}\n");
            }
            let escaped = value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('\t', "\\t");
            format!("{key}=\"{escaped}\"\n")
        })
        .collect()
}

pub fn is_name(key: &str) -> bool {
    key.len() <= 128
        && key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn closing_quote(quote: char, text: &str) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if c == quote && !escaped {
            let after = &text[at + 1..];
            let rest = after.split('\n').next().unwrap_or_default();
            let trimmed = rest.trim_start();
            if trimmed.is_empty() || (trimmed.len() < rest.len() && trimmed.starts_with('#')) {
                return Some(at);
            }
        }
        escaped = c == '\\' && !escaped;
    }
    None
}

fn unescape(value: &str) -> String {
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
