//! `--wait` for work the panel queues and reports by a `status` field.

use serde_json::Value;

use super::{Session, deploy};
use crate::args::WaitArgs;
use crate::error::{Error, Exit, Result};
use crate::output;

/// Prints what was queued, or with `--wait` what it ended as. `latest` reads its current state.
pub async fn finish(
    session: &Session,
    queued: Value,
    wait: &WaitArgs,
    what: &str,
    latest: impl AsyncFn() -> Result<Option<Value>>,
) -> Result<()> {
    if !wait.wait {
        output::item(session.json, &queued);
        return Ok(());
    }
    eprintln!("Waiting for the {what}...");
    let follow = async {
        loop {
            match latest().await {
                Ok(Some(current)) if is_finished(&current) => return Ok(current),
                Ok(_) => {}
                // A panel restarting meanwhile is waited out; the timeout bounds it.
                Err(error) if error.exit == Exit::General => eprintln!("{}", error.message),
                Err(error) => return Err(error),
            }
            tokio::time::sleep(deploy::poll_interval()).await;
        }
    };
    let finished = match tokio::time::timeout(wait.timeout, follow).await {
        Ok(finished) => finished?,
        Err(_) => {
            output::item(session.json, &queued);
            return Err(Error::new(Exit::Timeout, format!("The {what} is still going.")));
        }
    };
    output::item(session.json, &finished);

    match finished["status"].as_str() {
        Some("succeeded") => Ok(()),
        status => Err(Error::new(
            Exit::DeployFailed,
            format!("The {what} {}.", status.unwrap_or("did not succeed")),
        )),
    }
}

fn is_finished(current: &Value) -> bool {
    matches!(current["status"].as_str(), Some("succeeded" | "failed" | "cancelled"))
}
