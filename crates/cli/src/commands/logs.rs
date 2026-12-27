use serde_json::{Value, json};

use super::deploy::poll_interval;
use super::{Session, services};
use crate::error::Result;
use crate::output;

pub async fn deployment(session: &Session, id: u64, follow: bool) -> Result<()> {
    let path = format!("/v1/deployments/{id}/logs");
    let mut from = 0;
    loop {
        let query = [("from", u64::to_string(&from))];
        let chunk = session.client.get(&path, &query).await?;
        let text = chunk["text"].as_str().unwrap_or_default();
        let offset = chunk["offset"].as_u64().unwrap_or(from);
        print(session, &chunk, text, follow);
        let done = chunk["done"].as_bool() == Some(true);
        // One answer holds the whole rest of the log; following ends once a finished one adds nothing.
        if !follow || done && offset == from {
            return Ok(());
        }
        if !done {
            tokio::time::sleep(poll_interval()).await;
        }
        from = offset;
    }
}

/// The panel only answers with the last lines, so following prints what each answer adds.
pub async fn service(
    session: &Session,
    reference: &str,
    follow: bool,
    container: Option<String>,
    replica: Option<String>,
) -> Result<()> {
    let id = services::resolve(&session.client, reference).await?;
    let path = format!("/v1/services/{id}/logs");
    let mut query = Vec::new();
    query.extend(container.map(|container| ("container", container)));
    query.extend(replica.map(|replica| ("replica", replica)));

    let mut seen = String::new();
    loop {
        let answer = session.client.get(&path, &query).await?;
        let text = answer["text"].as_str().unwrap_or_default();
        if !follow {
            print(session, &answer, text, false);
            return Ok(());
        }
        let new = added(&seen, text);
        print(session, &json!({ "service_id": id, "text": new }), new, true);
        seen = text.to_string();
        tokio::time::sleep(poll_interval()).await;
    }
}

/// With `--json`, one object per answer; followed ones are one per line.
fn print(session: &Session, answer: &Value, text: &str, follow: bool) {
    match (session.json, follow) {
        (true, false) => output::json(answer),
        (true, true) if !text.is_empty() => output::line(&answer.to_string()),
        (true, true) => {}
        (false, _) => output::text(text),
    }
}

/// What `now` has beyond the longest run of whole lines it shares with the end of `before`.
fn added<'a>(before: &str, now: &'a str) -> &'a str {
    let starts = std::iter::once(0).chain(before.match_indices('\n').map(|(at, _)| at + 1));
    for start in starts {
        let tail = &before[start..];
        if !tail.is_empty() && now.starts_with(tail) {
            return &now[tail.len()..];
        }
    }
    now
}
