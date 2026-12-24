#[macro_export]
macro_rules! impl_builder_opts {
    ($builder:ident) => {
        impl<'a> $builder<'a> {
            /// Execute this operation through the Docker Engine API instead of
            /// the default Docker CLI path.
            pub fn api(mut self) -> Self {
                self.args.api = true;
                self
            }
            /// Set the maximum number of retries for this command.
            pub fn retry(mut self, max_retries: u32) -> Self {
                self.args.retry_limit = Some(max_retries);
                self
            }

            /// Attach a cancellation token to gracefully abort long-running commands.
            pub fn cancel_with(mut self, token: tokio_util::sync::CancellationToken) -> Self {
                self.args.cancel_token = Some(token);
                self
            }
        }
    };
}

/// Shared surface of the `docker … prune` builders. The `until` arm adds the age filter
/// for the object types whose prune command supports it.
macro_rules! impl_prune_builder {
    ($builder:ident) => {
        impl $builder<'_> {
            fn command(&self) -> $crate::docker::core::ArgBuilder {
                self.args.clone()
            }
        }
        $crate::docker::macros::impl_prune_builder!(@common $builder);
    };
    ($builder:ident, until) => {
        impl $builder<'_> {
            /// Only remove objects created before this duration (`24h`) or timestamp.
            pub fn until(mut self, until: impl Into<String>) -> Self {
                self.until = Some(until.into());
                self
            }

            fn command(&self) -> $crate::docker::core::ArgBuilder {
                let mut args = self.args.clone();
                if let Some(until) = &self.until {
                    args.filter(format_args!("until={until}"));
                }
                args
            }
        }
        $crate::docker::macros::impl_prune_builder!(@common $builder);
    };
    (@common $builder:ident) => {
        impl $builder<'_> {
            /// The exact shell command, with unsafe arguments quoted.
            pub fn print(&self) -> String {
                $crate::docker::macros::shell_preview(self.command())
            }

            pub async fn run(self) -> $crate::docker::DockerResult<$crate::docker::DockerOutput> {
                self.cli.execute(&self.command()).await
            }
        }
        $crate::impl_cli_builder_opts!($builder);
        impl $crate::exec::script::IntoCommand for $builder<'_> {
            fn build_str(&self) -> String {
                self.print()
            }
        }
    };
}
pub(crate) use impl_prune_builder;

pub(crate) fn shell_preview(args: crate::docker::core::ArgBuilder) -> String {
    let is_plain = |arg: &str| {
        !arg.is_empty()
            && arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_=.,:/+@".contains(c))
    };
    std::iter::once("docker".to_owned())
        .chain(args.build().into_iter().map(|arg| {
            if is_plain(&arg) {
                arg
            } else {
                crate::exec::script::shell_single_quote(&arg)
            }
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Builder options for commands that are intentionally CLI-only.
///
/// Keep `.api()` out of this implementation so unsupported operations cannot
/// accidentally opt into Engine API mode at compile time.
#[macro_export]
macro_rules! impl_cli_builder_opts {
    ($builder:ident) => {
        impl<'a> $builder<'a> {
            pub fn retry(mut self, max_retries: u32) -> Self {
                self.args.retry_limit = Some(max_retries);
                self
            }

            pub fn cancel_with(mut self, token: tokio_util::sync::CancellationToken) -> Self {
                self.args.cancel_token = Some(token);
                self
            }
        }
    };
}
