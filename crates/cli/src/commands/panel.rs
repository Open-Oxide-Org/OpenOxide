//! Commands that only work on the panel host, handed to its `openoxide-panel` wrapper.

use std::process::Command;

use crate::error::{Error, Exit, Result};

const WRAPPER: &str = "openoxide-panel";

pub fn run(args: &[String]) -> Result<u8> {
    let status = Command::new(WRAPPER).args(args).status().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::new(
                Exit::NotFound,
                format!(
                    "`{WRAPPER}` is not installed here. Run this on the panel host; re-running its installer adds it."
                ),
            )
        } else {
            Error::general(format!("Cannot run {WRAPPER}: {error}"))
        }
    })?;
    // No code means a signal ended it.
    Ok(status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1))
}

/// A command `openoxide` had before it became the remote CLI. Locked-out owners still type these.
pub fn legacy(command: &str, args: &[String]) -> Result<u8> {
    eprintln!("note: `openoxide {command}` is deprecated, use `{WRAPPER} {command}`.");
    let mut forwarded = vec![command.to_string()];
    forwarded.extend_from_slice(args);
    run(&forwarded)
}
