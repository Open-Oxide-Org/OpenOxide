pub use cmd::IntoCommand;
pub use condition::Condition;
pub use dsl::ShellIR;
pub use pipeline::{IfBuilder, IfThenBuilder, ScriptPipeline};
pub use sh_macros::sh;

/// `s` as exactly one quoted POSIX shell word, escaped by `shlex`.
/// A NUL byte cannot reach a program's arguments, so it is dropped, as `sh` itself would.
pub fn shell_single_quote(s: &str) -> String {
    match shlex::try_quote(s) {
        // Every word stays visibly quoted, including the ones `shlex` would leave bare.
        Ok(quoted) if quoted == s => format!("'{s}'"),
        Ok(quoted) => quoted.into_owned(),
        Err(shlex::QuoteError::Nul) => shell_single_quote(&s.replace('\0', "")),
        Err(_) => unreachable!("shlex only rejects NUL bytes"),
    }
}

pub mod cmd;
pub mod condition;
pub mod dsl;
pub mod macros;
pub mod pipeline;
#[cfg(test)]
pub mod tests;
