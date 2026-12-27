use std::io::Write;

use serde_json::Value;

/// Writes to stdout. A reader that went away (`| head`) is not an error.
pub fn text(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

pub fn line(line: &str) {
    text(&format!("{line}\n"));
}

pub fn json(value: &Value) {
    line(&format!("{value:#}"));
}

pub struct Column {
    pub title: &'static str,
    /// A JSON pointer into each row.
    pub pointer: &'static str,
}

pub const fn column(title: &'static str, pointer: &'static str) -> Column {
    Column { title, pointer }
}

pub fn list(as_json: bool, rows: Vec<Value>, columns: &[Column]) {
    if as_json {
        json(&Value::Array(rows));
        return;
    }
    let mut table = vec![
        columns
            .iter()
            .map(|column| column.title.to_string())
            .collect::<Vec<_>>(),
    ];
    for row in &rows {
        table.push(columns.iter().map(|column| cell(row.pointer(column.pointer))).collect());
    }
    let widths: Vec<usize> = (0..columns.len())
        .map(|at| table.iter().map(|row| row[at].chars().count()).max().unwrap_or(0))
        .collect();
    for row in table {
        let cells: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        line(cells.join("  ").trim_end());
    }
}

/// One resource: JSON as sent, or one `field: value` line each.
pub fn item(as_json: bool, value: &Value) {
    if as_json {
        json(value);
        return;
    }
    fields("", value);
}

fn fields(prefix: &str, value: &Value) {
    let Some(object) = value.as_object() else {
        line(&cell(Some(value)));
        return;
    };
    for (key, value) in object {
        let name = format!("{prefix}{key}");
        match value {
            Value::Null => {}
            Value::Object(_) => fields(&format!("{name}."), value),
            // Multi-line text such as a log is easier to read as a block.
            Value::String(text) if text.contains('\n') => line(&format!("{name}:\n{}", clean(text))),
            _ => line(&format!("{name}: {}", cell(Some(value)))),
        }
    }
}

fn cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "-".to_string(),
        Some(Value::String(text)) => clean(text).replace('\n', " "),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| cell(Some(item.get("name").unwrap_or(item))))
            .collect::<Vec<_>>()
            .join(","),
        Some(other) => other.to_string(),
    }
}

/// Drops control characters, so a name cannot drive the terminal.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}
