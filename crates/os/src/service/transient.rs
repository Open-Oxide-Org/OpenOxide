use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

/// `systemd-run`: a program in its own transient unit, which outlives whatever started it.
pub struct TransientUnitBuilder<'a> {
    executor: &'a CommandExecutor,
    unit: String,
    program: String,
    args: Vec<String>,
    collect: bool,
}

impl<'a> TransientUnitBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor, unit: impl IntoCommand, program: impl IntoCommand) -> Self {
        Self {
            executor,
            unit: unit.build_str(),
            program: program.build_str(),
            args: Vec::new(),
            collect: false,
        }
    }

    pub fn args<I: IntoIterator<Item = S>, S: Into<String>>(mut self, args: I) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Unloads the unit when it ends, even failed, so its name can be used again.
    pub fn collect(mut self) -> Self {
        self.collect = true;
        self
    }

    pub fn argv(&self) -> Vec<String> {
        let mut argv = vec!["--quiet".to_string(), format!("--unit={}", self.unit)];
        if self.collect {
            argv.push("--collect".into());
        }
        argv.push("--".into());
        argv.push(self.program.clone());
        argv.extend(self.args.iter().cloned());
        argv
    }

    /// Returns once systemd has started the unit, not once it ends.
    pub async fn run(self) -> ExecResult<ExecOutput> {
        self.executor.run("systemd-run", self.argv()).await
    }
}

impl IntoCommand for TransientUnitBuilder<'_> {
    fn build_str(&self) -> String {
        std::iter::once("systemd-run".to_string())
            .chain(self.argv().into_iter().map(|arg| escape_arg(&arg)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[cfg(test)]
#[path = "transient_test.rs"]
mod tests;
