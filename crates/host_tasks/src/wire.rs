use serde_json::Value;

use crate::HostTask;

impl HostTask {
    /// The task a panel sent, or `None` when this build would not carry all of it out: it does not
    /// know the name, or the request asks for something `serde` would silently drop.
    pub fn from_wire(bytes: &[u8]) -> Option<Self> {
        let sent: Value = serde_json::from_slice(bytes).ok()?;
        let task: Self = serde_json::from_value(sent.clone()).ok()?;
        let understood = serde_json::to_value(&task).ok()?;
        keeps_every_field(&sent, &understood).then_some(task)
    }
}

fn keeps_every_field(sent: &Value, understood: &Value) -> bool {
    match (sent, understood) {
        (Value::Object(sent), Value::Object(understood)) => sent.iter().all(|(key, value)| match understood.get(key) {
            Some(kept) => keeps_every_field(value, kept),
            // A newer panel's unset option asks for nothing.
            None => value.is_null(),
        }),
        (Value::Array(sent), Value::Array(understood)) => sent
            .iter()
            .zip(understood)
            .all(|(value, kept)| keeps_every_field(value, kept)),
        _ => true,
    }
}
