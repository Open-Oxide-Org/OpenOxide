use super::command::FirewallCommandBuilder;
use super::spec::{FirewallRuleSpec, RuleComment};
use crate::exec::CommandExecutor;
use crate::exec::script::IntoCommand;
use crate::exec::{ExecOutput, ExecResult};

pub struct UfwCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> UfwCli<'a> {
    pub fn add(&self, spec: FirewallRuleSpec) -> UfwAddBuilder<'a> {
        UfwAddBuilder(self.command(spec.ufw_args()))
    }

    /// Deletes by the rule's own words: numbers shift whenever another rule changes.
    pub fn delete(&self, spec: FirewallRuleSpec) -> FirewallCommandBuilder<'a> {
        let mut args = vec!["--force".to_string(), "delete".to_string()];
        args.extend(spec.ufw_args());
        self.command(args)
    }

    /// The user's rules as commands; unlike `status` it also lists them while ufw is inactive.
    pub fn show_added(&self) -> FirewallCommandBuilder<'a> {
        self.command(vec!["show".to_string(), "added".to_string()])
    }

    fn command(&self, args: Vec<String>) -> FirewallCommandBuilder<'a> {
        FirewallCommandBuilder::new(self.executor, "ufw", args)
    }
}

pub struct UfwAddBuilder<'a>(FirewallCommandBuilder<'a>);

impl<'a> UfwAddBuilder<'a> {
    /// Puts the rule first: ufw stops at the first match.
    pub fn prepend(self) -> Self {
        Self(self.0.leading("prepend"))
    }

    /// ufw takes the comment as the rule's last words.
    pub fn comment(self, comment: RuleComment) -> Self {
        Self(self.0.trailing(["comment", comment.as_str()]))
    }

    pub async fn run(self) -> ExecResult<ExecOutput> {
        self.0.run().await
    }
}

impl IntoCommand for UfwAddBuilder<'_> {
    fn build_str(&self) -> String {
        self.0.build_str()
    }
}
