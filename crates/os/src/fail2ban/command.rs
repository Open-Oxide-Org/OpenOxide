use super::FAIL2BAN_CLIENT;
use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

pub struct Fail2banCommandBuilder<'a> {
    executor: &'a CommandExecutor,
    args: Vec<String>,
}

impl<'a> Fail2banCommandBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, args: Vec<String>) -> Self {
        Self { executor, args }
    }

    pub async fn run(self) -> ExecResult<ExecOutput> {
        self.executor.run(FAIL2BAN_CLIENT, &self.args).await
    }
}

impl IntoCommand for Fail2banCommandBuilder<'_> {
    fn build_str(&self) -> String {
        std::iter::once(FAIL2BAN_CLIENT.to_string())
            .chain(self.args.iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
