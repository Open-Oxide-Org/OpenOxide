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
    args.preview()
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

/// The boilerplate of a `docker` handle builder.
///
/// The struct form declares a builder that holds `cli`, `args` and its positional arguments, which
/// always follow the flags. `api`/`cli` picks whether `.api()` exists, and the bracketed list picks
/// what is generated: `run`, `argv`, `print`, `into_command`, `json(Row)`.
///
/// The `impl` form adds setters to a builder written by hand. Each setter is `kind name = "--flag"`:
///
/// | kind | argument | appends |
/// |---|---|---|
/// | `flag` | | the flag |
/// | `switch` | `bool` | the flag when true |
/// | `text` / `value` | `impl Into<String>` / `impl AsRef<str>` | flag, value |
/// | `display(T)` / `as_str(T)` | `T` | flag, `value.to_string()` / `value.as_str()` |
/// | `kv` | key, value | flag, `key=value` |
/// | `global` | `impl Into<String>` | flag, value, before the subcommand |
///
/// `label name;` and `arg name;` push `--label k=v` and a bare word, `filter name(T);` and
/// `filters name(T);` push `--filter`, and `compose_scope;` adds the four compose project options.
macro_rules! docker_cmd {
    (@opts api $name:ident) => {
        $crate::impl_builder_opts!($name);
    };
    (@opts cli $name:ident) => {
        $crate::impl_cli_builder_opts!($name);
    };

    (@item $name:ident run) => {
        impl $name<'_> {
            pub async fn run(self) -> $crate::docker::DockerResult<$crate::docker::DockerOutput> {
                self.cli.execute(&self.full_args()).await
            }
        }
    };
    (@item $name:ident json($row:ty)) => {
        impl $name<'_> {
            pub async fn run_json(mut self) -> $crate::docker::DockerResult<Vec<$row>> {
                self.args.pair("--format", "{{json .}}");
                self.cli.execute_json_lines(&self.full_args()).await
            }
        }
    };
    (@item $name:ident argv) => {
        impl $name<'_> {
            /// The arguments exactly as `docker` receives them, one element per argument.
            pub fn argv(&self) -> Vec<String> {
                self.full_args().build()
            }
        }
    };
    (@item $name:ident print) => {
        impl $name<'_> {
            /// The command as it would be run, for logs and tests.
            pub fn print(&self) -> String {
                self.full_args().preview()
            }
        }
    };
    (@item $name:ident into_command) => {
        impl $crate::exec::script::IntoCommand for $name<'_> {
            fn build_str(&self) -> String {
                self.full_args().preview()
            }
        }
    };

    (@set $(#[$meta:meta])* flag $name:ident = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self) -> Self {
            self.args.flag($flag);
            self
        }
    };
    (@set $(#[$meta:meta])* switch $name:ident = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self, enabled: bool) -> Self {
            self.args.flag_if($flag, enabled);
            self
        }
    };
    (@set $(#[$meta:meta])* text $name:ident = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self, value: impl Into<String>) -> Self {
            self.args.pair($flag, value.into());
            self
        }
    };
    (@set $(#[$meta:meta])* value $name:ident = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self, value: impl AsRef<str>) -> Self {
            self.args.pair($flag, value);
            self
        }
    };
    (@set $(#[$meta:meta])* display $name:ident($ty:ty) = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self, value: $ty) -> Self {
            self.args.pair($flag, value.to_string());
            self
        }
    };
    (@set $(#[$meta:meta])* as_str $name:ident($ty:ty) = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self, value: $ty) -> Self {
            self.args.pair($flag, value.as_str());
            self
        }
    };
    (@set $(#[$meta:meta])* kv $name:ident = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self, key: impl AsRef<str>, value: impl AsRef<str>) -> Self {
            self.args.pair($flag, format!("{}={}", key.as_ref(), value.as_ref()));
            self
        }
    };
    (@set $(#[$meta:meta])* global $name:ident = $flag:literal) => {
        $(#[$meta])*
        pub fn $name(mut self, value: impl Into<String>) -> Self {
            self.args.insert_pair(1, $flag, value.into());
            self
        }
    };
    (@set $(#[$meta:meta])* label $name:ident) => {
        $(#[$meta])*
        pub fn $name(mut self, key: impl AsRef<str>, value: impl AsRef<str>) -> Self {
            self.args.label(key, value);
            self
        }
    };
    (@set $(#[$meta:meta])* arg $name:ident) => {
        $(#[$meta])*
        pub fn $name(mut self, value: impl Into<String>) -> Self {
            self.args.push(value.into());
            self
        }
    };
    (@set $(#[$meta:meta])* filter $name:ident($ty:ty)) => {
        $(#[$meta])*
        pub fn $name(mut self, filter: $ty) -> Self {
            self.args.filter(filter);
            self
        }
    };
    (@set $(#[$meta:meta])* filters $name:ident($ty:ty)) => {
        $(#[$meta])*
        pub fn $name(mut self, filters: impl IntoIterator<Item = $ty>) -> Self {
            for filter in filters {
                self.args.filter(filter);
            }
            self
        }
    };
    (@set compose_scope) => {
        $crate::docker::macros::docker_cmd!(@set
            /// Specify an alternate compose file
            global file = "--file");
        $crate::docker::macros::docker_cmd!(@set
            /// Specify an alternate environment file
            global env_file = "--env-file");
        $crate::docker::macros::docker_cmd!(@set
            /// Specify an alternate project name
            global project = "--project-name");
        $crate::docker::macros::docker_cmd!(@set
            /// Specify a profile to enable
            global profile = "--profile");
    };

    (
        impl $builder:ident {
            $($(#[$meta:meta])* $kind:ident $($name:ident)? $(($ty:ty))? $(= $flag:literal)?;)*
        }
    ) => {
        impl<'a> $builder<'a> {
            $($crate::docker::macros::docker_cmd!(@set $(#[$meta])* $kind $($name)? $(($ty))? $(= $flag)?);)*
        }
    };

    (
        $(#[$doc:meta])*
        pub struct $builder:ident($($field:ident),*) = [$($word:literal),+], $mode:ident,
            [$($item:ident $(($row:ty))?),+] $setters:tt
    ) => {
        $(#[$doc])*
        pub struct $builder<'a> {
            pub(crate) cli: &'a $crate::docker::DockerCli,
            pub(crate) args: $crate::docker::core::ArgBuilder,
            $(pub(crate) $field: String,)*
        }

        impl<'a> $builder<'a> {
            pub(crate) fn new(cli: &'a $crate::docker::DockerCli $(, $field: impl Into<String>)*) -> Self {
                Self {
                    cli,
                    args: $crate::docker::core::ArgBuilder::cmd(&[$($word),+]),
                    $($field: $field.into(),)*
                }
            }

            fn full_args(&self) -> $crate::docker::core::ArgBuilder {
                #[allow(unused_mut)]
                let mut args = self.args.clone();
                $(args.push(&self.$field);)*
                args
            }
        }

        $crate::docker::macros::docker_cmd!(impl $builder $setters);
        $crate::docker::macros::docker_cmd!(@opts $mode $builder);
        $($crate::docker::macros::docker_cmd!(@item $builder $item $(($row))?);)+
    };
}
pub(crate) use docker_cmd;
