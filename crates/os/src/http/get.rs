use crate::exec::script::{IntoCommand, shell_single_quote};
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

#[derive(bon::Builder)]
#[builder(
    builder_type(name = HttpGetBuilder, vis = "pub"),
    start_fn(name = builder, vis = ""),
    finish_fn(name = finish, vis = ""),
    derive(Clone)
)]
struct HttpGetSpec<'a> {
    #[builder(start_fn)]
    executor: &'a CommandExecutor,
    #[builder(start_fn)]
    url: String,
    #[builder(field)]
    ipv4: bool,
    #[builder(field)]
    ipv6: bool,
    #[builder(field)]
    fail_ok: bool,
    #[builder(default = 5, name = timeout)]
    timeout_secs: u32,
    #[builder(name = connect_timeout)]
    connect_timeout_secs: Option<u32>,
    #[builder(default = true)]
    silent: bool,
    #[builder(default)]
    follow: bool,
    #[builder(default)]
    fail_on_error: bool,
    #[builder(name = output, into)]
    output_path: Option<String>,
}

impl<'a> HttpGetBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor, url: impl IntoCommand) -> Self {
        HttpGetSpec::builder(executor, url.build_str())
    }
}

impl<'a, S: http_get_builder::State> HttpGetBuilder<'a, S> {
    pub fn ipv4(mut self) -> Self {
        self.ipv4 = true;
        self.ipv6 = false;
        self
    }

    pub fn ipv6(mut self) -> Self {
        self.ipv6 = true;
        self.ipv4 = false;
        self
    }

    pub fn fail_ok(mut self) -> Self {
        self.fail_ok = true;
        self
    }
}

impl<'a, S: http_get_builder::IsComplete> HttpGetBuilder<'a, S> {
    pub async fn execute(self) -> ExecResult<ExecOutput> {
        self.finish().execute().await
    }
}

impl<'a> HttpGetSpec<'a> {
    pub async fn execute(self) -> ExecResult<ExecOutput> {
        if self.fail_ok {
            let command = self.build_str();
            return self.executor.run("sh", ["-c", command.as_str()]).await;
        }

        let mut args = Vec::new();
        if self.ipv4 {
            args.push("-4".to_owned());
        }
        if self.ipv6 {
            args.push("-6".to_owned());
        }
        if self.silent {
            args.push("-s".to_owned());
        }
        if self.fail_on_error {
            args.push("-f".to_owned());
            args.push("-S".to_owned());
        }
        if self.follow {
            args.push("-L".to_owned());
        }
        if let Some(connect_timeout) = self.connect_timeout_secs {
            args.extend(["--connect-timeout".to_owned(), connect_timeout.to_string()]);
        }
        if let Some(ref output_path) = self.output_path {
            args.extend(["-o".to_owned(), output_path.clone()]);
        }
        args.extend(["-m".to_owned(), self.timeout_secs.to_string(), self.url]);
        self.executor.run("curl", args).await
    }
}

impl IntoCommand for HttpGetSpec<'_> {
    fn build_str(&self) -> String {
        let safe_url = shell_single_quote(&self.url);
        let mut args = Vec::new();
        if self.ipv4 {
            args.push("-4".to_owned());
        }
        if self.ipv6 {
            args.push("-6".to_owned());
        }
        if self.silent {
            args.push("-s".to_owned());
        }
        if self.fail_on_error {
            args.push("-f".to_owned());
            args.push("-S".to_owned());
        }
        if self.follow {
            args.push("-L".to_owned());
        }
        if let Some(connect_timeout) = self.connect_timeout_secs {
            args.push("--connect-timeout".to_owned());
            args.push(connect_timeout.to_string());
        }
        if let Some(ref output_path) = self.output_path {
            args.push("-o".to_owned());
            args.push(shell_single_quote(output_path));
        }
        args.push("-m".to_owned());
        args.push(self.timeout_secs.to_string());
        args.push(safe_url);

        let command = format!("curl {}", args.join(" "));
        if self.fail_ok {
            format!("{command} || true")
        } else {
            command
        }
    }
}

impl<'a, S: http_get_builder::IsComplete> IntoCommand for HttpGetBuilder<'a, S> {
    fn build_str(&self) -> String {
        self.clone().finish().build_str()
    }
}
