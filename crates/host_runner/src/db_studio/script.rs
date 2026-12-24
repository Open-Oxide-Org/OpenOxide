//! Folds the results of a script's statements into the one result the studio shows.

use super::{Output, StudioError};

#[derive(Debug, Default)]
pub struct Script {
    total: usize,
    /// The number, from 1, of the statement running now; 0 before the first.
    current: usize,
    shown: Option<(usize, Output)>,
    affected: Option<u64>,
}

impl Script {
    pub fn expect(&mut self, total: usize) {
        self.total = total;
    }

    /// Moves on to the next statement; `true` if it is the last one.
    pub fn start_next(&mut self) -> bool {
        self.current += 1;
        self.current == self.total
    }

    /// The latest result with columns is the one shown, else the latest result.
    pub fn record(&mut self, output: Output) {
        if let Some(affected) = output.affected_rows {
            self.affected = Some(self.affected.unwrap_or(0).saturating_add(affected));
        }
        let shown_has_columns = self.shown.as_ref().is_some_and(|(_, shown)| !shown.columns.is_empty());
        if !output.columns.is_empty() || !shown_has_columns {
            self.shown = Some((self.current, output));
        }
    }

    pub fn finish(&mut self) -> Output {
        let Some((number, mut output)) = self.shown.take() else {
            return Output::default();
        };
        output.affected_rows = self.affected;
        if self.total > 1 {
            let source = if output.columns.is_empty() {
                String::new()
            } else {
                format!(" (showing result from statement {number})")
            };
            output.notice = Some(format!("Executed {} statements{source}.", self.total));
        }
        output
    }

    /// Says which statement of a script failed, and whether others had already run.
    pub fn explain(&self, mut error: StudioError, read_only: bool) -> StudioError {
        if self.total < 2 || self.current == 0 {
            return error;
        }
        let (StudioError::ReadOnly(message)
        | StudioError::Invalid(message)
        | StudioError::Timeout(message)
        | StudioError::Unreachable(message)) = &mut error;
        let earlier = if read_only || self.current == 1 {
            ""
        } else {
            " The statements before it already ran."
        };
        let ending = if message.ends_with(['.', '!', '?']) { "" } else { "." };
        *message = format!(
            "Statement {} of {} failed: {message}{ending}{earlier}",
            self.current, self.total
        );
        error
    }
}
