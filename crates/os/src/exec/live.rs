//! Running a script so that its output leaves the process line by line, for a reader following it.

/// `$1` is the script. `stdbuf` covers stdio programs and `PYTHONUNBUFFERED` covers Python; a host
/// without `stdbuf` runs the script all the same.
const LINE_BUFFERED: &str = r#"export PYTHONUNBUFFERED=1; line=; command -v stdbuf >/dev/null 2>&1 && line='stdbuf -oL -eL'; exec $line sh -c "$1""#;

/// The program and arguments that run `script` line-buffered, with no shell quoting involved.
pub fn line_buffered_script(script: impl Into<String>) -> (&'static str, [String; 4]) {
    ("sh", ["-c".into(), LINE_BUFFERED.into(), "sh".into(), script.into()])
}

#[cfg(test)]
#[path = "live_test.rs"]
mod tests;
