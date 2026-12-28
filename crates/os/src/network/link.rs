use super::NetworkCommandBuilder;
use crate::exec::CommandExecutor;

/// One network interface, by name.
pub struct LinkBuilder<'a> {
    executor: &'a CommandExecutor,
    name: String,
}

impl<'a> LinkBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, name: String) -> Self {
        Self { executor, name }
    }

    pub fn delete(self) -> NetworkCommandBuilder<'a> {
        NetworkCommandBuilder::new(
            self.executor,
            "ip",
            vec!["link".into(), "delete".into(), "dev".into(), self.name],
        )
    }
}
