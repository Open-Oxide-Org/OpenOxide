use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

/// `test -L`: succeeds only when the path itself is a symbolic link, whatever it points at.
pub struct FileSymlinkBuilder<'a> {
    executor: &'a CommandExecutor,
    path: String,
}

impl<'a> FileSymlinkBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor, path: String) -> Self {
        Self { executor, path }
    }
    pub async fn run(self) -> ExecResult<ExecOutput> {
        self.executor.run("test", &["-L", &self.path]).await
    }
}

impl<'a> IntoCommand for FileSymlinkBuilder<'a> {
    fn build_str(&self) -> String {
        format!("test -L {}", escape_arg(&self.path))
    }
}
