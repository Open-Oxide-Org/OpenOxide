pub fn encode_query_public(value: &str) -> String {
    percent_encode(value, b"")
}

fn encode_query(value: &str) -> String {
    percent_encode(value, b"")
}

/// Image references keep `/`, `:` and `@` in a path segment.
pub(crate) fn encode_path(value: &str) -> String {
    percent_encode(value, b"/:@")
}

fn percent_encode(value: &str, keep: &[u8]) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ if keep.contains(&b) => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn query_path(path: &str, query: Vec<(&str, String)>) -> String {
    if query.is_empty() {
        return path.into();
    }
    let query = query
        .into_iter()
        .map(|(key, value)| format!("{key}={}", encode_query(&value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{path}?{query}")
}

/// `--filter key=value` flags as the Engine's `{"key": ["value"]}` map.
fn filters<'a>(pairs: impl Iterator<Item = &'a str>) -> serde_json::Map<String, serde_json::Value> {
    let mut filters = serde_json::Map::new();
    for pair in pairs {
        let (key, value) = pair.split_once('=').unwrap_or(("name", pair));
        if let Some(values) = filters
            .entry(key.to_owned())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
        {
            values.push(serde_json::json!(value));
        }
    }
    filters
}

fn key_value(pair: &str) -> DockerResult<(&str, &str)> {
    pair.split_once('=')
        .ok_or_else(|| DockerError::Docker(format!("expected KEY=VALUE, got {pair:?}")))
}

fn number<T: std::str::FromStr>(value: &str) -> DockerResult<T> {
    value
        .parse()
        .map_err(|_| DockerError::Docker(format!("invalid number {value:?}")))
}

fn nano_cpus(value: &str) -> DockerResult<i64> {
    match value.parse::<f64>() {
        Ok(cpus) if cpus.is_finite() && cpus >= 0.0 => Ok((cpus * 1_000_000_000.0) as i64),
        _ => Err(DockerError::Docker(format!("invalid CPU count {value:?}"))),
    }
}
