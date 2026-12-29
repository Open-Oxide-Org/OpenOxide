use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

/// One firewall program call with already-typed arguments.
pub struct FirewallCommandBuilder<'a> {
    executor: &'a CommandExecutor,
    program: &'static str,
    args: Vec<String>,
}

impl<'a> FirewallCommandBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, program: &'static str, args: Vec<String>) -> Self {
        Self {
            executor,
            program,
            args,
        }
    }

    pub(crate) fn trailing<const N: usize>(mut self, args: [&str; N]) -> Self {
        self.args.extend(args.map(str::to_string));
        self
    }

    pub(crate) fn leading(mut self, arg: &str) -> Self {
        self.args.insert(0, arg.to_string());
        self
    }

    pub async fn run(self) -> ExecResult<ExecOutput> {
        self.executor.run(self.program, &self.args).await
    }
}

impl IntoCommand for FirewallCommandBuilder<'_> {
    fn build_str(&self) -> String {
        std::iter::once(self.program.to_string())
            .chain(self.args.iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
