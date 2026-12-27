use super::action::ProcessActionBuilder;
use crate::exec::CommandExecutor;
use crate::exec::script::IntoCommand;

pub struct ProcessBuilder<'a> {
    executor: &'a CommandExecutor,
    pid_or_name: String,
}

impl<'a> ProcessBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor, pid_or_name: impl IntoCommand) -> Self {
        Self {
            executor,
            pid_or_name: pid_or_name.build_str(),
        }
    }
    pub fn kill(self) -> ProcessActionBuilder<'a> {
        ProcessActionBuilder::new(
            self.executor,
            vec!["kill".to_string(), "-9".to_string(), self.pid_or_name],
        )
    }
    pub fn stop(self) -> ProcessActionBuilder<'a> {
        ProcessActionBuilder::new(
            self.executor,
            vec!["kill".to_string(), "-STOP".to_string(), self.pid_or_name],
        )
    }
    pub fn resume(self) -> ProcessActionBuilder<'a> {
        ProcessActionBuilder::new(
            self.executor,
            vec!["kill".to_string(), "-CONT".to_string(), self.pid_or_name],
        )
    }
    pub fn status(self) -> ProcessActionBuilder<'a> {
        ProcessActionBuilder::new(
            self.executor,
            vec!["ps".to_string(), "-p".to_string(), self.pid_or_name],
        )
    }
    pub fn priority(self) -> ProcessActionBuilder<'a> {
        ProcessActionBuilder::new(
            self.executor,
            vec!["ps".into(), "-o".into(), "ni=".into(), "-p".into(), self.pid_or_name],
        )
    }
    pub fn set_priority(self, val: impl IntoCommand) -> ProcessActionBuilder<'a> {
        ProcessActionBuilder::new(
            self.executor,
            vec![
                "renice".to_string(),
                val.build_str(),
                "-p".to_string(),
                self.pid_or_name,
            ],
        )
    }
}

#[derive(bon::Builder)]
#[builder(
    builder_type(name = PkillBuilder, vis = "pub"),
    start_fn(name = builder, vis = ""),
    finish_fn(name = finish, vis = "")
)]
struct PkillSpec<'a> {
    #[builder(start_fn)]
    executor: &'a CommandExecutor,
    #[builder(field)]
    signal: Option<String>,
    #[builder(field)]
    env_var: Option<(String, String)>,
    #[builder(default = true)]
    full_match: bool,
    #[builder(default)]
    exact_match: bool,
    #[builder(into)]
    user: Option<String>,
    #[builder(into)]
    pattern: Option<String>,
}

impl<'a> PkillBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor) -> Self {
        PkillSpec::builder(executor)
    }
}

impl<'a, S: pkill_builder::State> PkillBuilder<'a, S> {
    pub fn signal(mut self, sig: impl Into<String>) -> Self {
        self.signal = Some(sig.into());
        self
    }

    pub fn sigkill(mut self) -> Self {
        self.signal = Some("9".to_string());
        self
    }

    pub fn sigterm(mut self) -> Self {
        self.signal = Some("15".to_string());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env_var = Some((key.into(), value.into()));
        self
    }
}

impl<'a, S: pkill_builder::IsComplete> PkillBuilder<'a, S> {
    pub async fn run(self) -> crate::exec::ExecResult<crate::exec::ExecOutput> {
        self.finish().run().await
    }
}

impl<'a> PkillSpec<'a> {
    pub async fn run(self) -> crate::exec::ExecResult<crate::exec::ExecOutput> {
        let mut args = Vec::new();
        if let Some(sig) = &self.signal {
            args.push(format!("-{}", sig));
        }
        if self.full_match {
            args.push("-f".to_string());
        }
        if self.exact_match {
            args.push("-x".to_string());
        }
        if let Some(u) = &self.user {
            args.push("-u".to_string());
            args.push(u.clone());
        }
        if let Some((k, v)) = &self.env_var {
            args.push(format!("{}={}", k, v));
        } else if let Some(p) = &self.pattern {
            args.push(p.clone());
        }

        self.executor.run("pkill", &args).await
    }
}
