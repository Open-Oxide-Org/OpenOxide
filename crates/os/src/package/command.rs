use crate::escape_arg;
use crate::exec::script::IntoCommand;

/// Keeps apt unattended: kept config files, and a wait for another apt instead of a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AptOption {
    ConfDefault,
    ConfOld,
    LockTimeout(u32),
}

impl AptOption {
    pub const UNATTENDED: [Self; 3] = [Self::ConfDefault, Self::ConfOld, Self::LockTimeout(300)];

    fn value(self) -> String {
        match self {
            Self::ConfDefault => "Dpkg::Options::=--force-confdef".into(),
            Self::ConfOld => "Dpkg::Options::=--force-confold".into(),
            Self::LockTimeout(seconds) => format!("DPkg::Lock::Timeout={seconds}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AptEnv {
    NonInteractive,
    /// Lists services needing a restart instead of restarting them.
    NeedrestartList,
}

impl AptEnv {
    pub const UNATTENDED: [Self; 2] = [Self::NonInteractive, Self::NeedrestartList];

    pub const fn pair(self) -> (&'static str, &'static str) {
        match self {
            Self::NonInteractive => ("DEBIAN_FRONTEND", "noninteractive"),
            Self::NeedrestartList => ("NEEDRESTART_MODE", "l"),
        }
    }
}

/// One package-manager call, ready to be run inside its own unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageCommand {
    program: &'static str,
    args: Vec<String>,
    env: Vec<(&'static str, &'static str)>,
}

impl PackageCommand {
    pub(crate) fn apt(args: impl IntoIterator<Item = String>) -> Self {
        let options = AptOption::UNATTENDED
            .into_iter()
            .flat_map(|option| ["-o".to_string(), option.value()]);
        Self {
            program: "apt-get",
            args: options.chain(args).collect(),
            env: AptEnv::UNATTENDED.into_iter().map(AptEnv::pair).collect(),
        }
    }

    pub(crate) fn dnf(args: impl IntoIterator<Item = String>) -> Self {
        Self {
            program: "dnf",
            args: args.into_iter().collect(),
            env: Vec::new(),
        }
    }

    pub fn program(&self) -> &'static str {
        self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn env(&self) -> &[(&'static str, &'static str)] {
        &self.env
    }
}

impl IntoCommand for PackageCommand {
    fn build_str(&self) -> String {
        std::iter::once(self.program.to_string())
            .chain(self.args.iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub(crate) fn words<'a>(words: impl IntoIterator<Item = &'a str>) -> impl Iterator<Item = String> {
    words.into_iter().map(str::to_string)
}
