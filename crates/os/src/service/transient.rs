use std::time::Duration;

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
    on_active: Option<Duration>,
    env: Vec<(String, String)>,
    remain_after_exit: bool,
    output: Option<String>,
}

impl<'a> TransientUnitBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor, unit: impl IntoCommand, program: impl IntoCommand) -> Self {
        Self {
            executor,
            unit: unit.build_str(),
            program: program.build_str(),
            args: Vec::new(),
            collect: false,
            on_active: None,
            env: Vec::new(),
            remain_after_exit: false,
            output: None,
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

    /// Starts the unit only after `delay`, from a timer named `<unit>.timer`.
    pub fn on_active(mut self, delay: Duration) -> Self {
        self.on_active = Some(delay);
        self
    }

    pub fn setenv(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Keeps a finished unit loaded, so its result can still be asked for.
    pub fn remain_after_exit(mut self) -> Self {
        self.remain_after_exit = true;
        self
    }

    /// Appends standard output and error to a file on the host.
    pub fn append_output_to(mut self, path: impl Into<String>) -> Self {
        self.output = Some(path.into());
        self
    }

    pub fn argv(&self) -> Vec<String> {
        let mut argv = vec!["--quiet".to_string(), format!("--unit={}", self.unit)];
        if self.collect {
            argv.push("--collect".into());
        }
        if let Some(delay) = self.on_active {
            argv.push(format!("--on-active={}s", delay.as_secs()));
        }
        argv.extend(self.env.iter().map(|(key, value)| format!("--setenv={key}={value}")));
        if self.remain_after_exit {
            argv.push("--remain-after-exit".into());
        }
        if let Some(path) = &self.output {
            argv.push(format!("--property=StandardOutput=append:{path}"));
            argv.push(format!("--property=StandardError=append:{path}"));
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
