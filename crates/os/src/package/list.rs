use super::{PackageManager, detect_manager};
use crate::exec::script::{IntoCommand, sh};
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

#[allow(unused_macros)]
macro_rules! rust {
    ($($t:tt)*) => { $($t)* };
}

pub struct PackageListInstalledBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: Option<PackageManager>,
}

/// One line of [`PackageListInstalledBuilder::fields`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackage {
    pub name: String,
    pub version: String,
    pub arch: String,
}

/// Reads `name<TAB>version<TAB>arch` lines; an apt line also leads with its state, and only
/// installed ones count.
pub fn parse_installed(manager: PackageManager, output: &str) -> Vec<InstalledPackage> {
    output
        .lines()
        .filter_map(|line| {
            let line = match manager {
                PackageManager::Apt => {
                    let (state, rest) = line.split_once('\t')?;
                    state.trim().ends_with('i').then_some(rest)?
                }
                _ => line,
            };
            let mut fields = line.split('\t');
            Some(InstalledPackage {
                name: fields.next().filter(|name| !name.is_empty())?.to_string(),
                version: fields.next()?.to_string(),
                arch: fields.next()?.trim().to_string(),
            })
        })
        .collect()
}

/// The machine-readable listing; only apt and dnf have one here.
pub struct PackageListFieldsBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: PackageManager,
}

impl PackageListFieldsBuilder<'_> {
    pub fn command(&self) -> (&'static str, &'static [&'static str]) {
        match self.manager {
            PackageManager::Apt => (
                "dpkg-query",
                &[
                    "-W",
                    "-f=${db:Status-Abbrev}\\t${Package}\\t${Version}\\t${Architecture}\\n",
                ],
            ),
            _ => ("rpm", &["-qa", "--qf", "%{NAME}\\t%{VERSION}-%{RELEASE}\\t%{ARCH}\\n"]),
        }
    }

    pub async fn run(self) -> ExecResult<ExecOutput> {
        let (program, args) = self.command();
        self.executor.run(program, args).await
    }
}

impl IntoCommand for PackageListFieldsBuilder<'_> {
    fn build_str(&self) -> String {
        let (program, args) = self.command();
        std::iter::once(program.to_string())
            .chain(args.iter().map(crate::escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl<'a> PackageListInstalledBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor) -> Self {
        Self {
            executor,
            manager: None,
        }
    }
    pub fn manager(mut self, mgr: PackageManager) -> Self {
        self.manager = Some(mgr);
        self
    }
    /// Tab-separated name, version and arch, read by [`parse_installed`].
    pub fn fields(self) -> PackageListFieldsBuilder<'a> {
        PackageListFieldsBuilder {
            executor: self.executor,
            manager: self.manager.unwrap_or(PackageManager::Apt),
        }
    }
    pub async fn run(self) -> ExecResult<ExecOutput> {
        let mgr = match self.manager {
            Some(m) => m,
            None => detect_manager(self.executor).await,
        };
        match mgr {
            PackageManager::Apt => self.executor.run("dpkg", &["-l"]).await,
            PackageManager::Dnf => self.executor.run("rpm", &["-qa"]).await,
            PackageManager::Yum => self.executor.run("rpm", &["-qa"]).await,
            PackageManager::Apk => self.executor.run("apk", &["info"]).await,
            PackageManager::Pacman => self.executor.run("pacman", &["-Q"]).await,
            PackageManager::Zypper => self.executor.run("rpm", &["-qa"]).await,
            PackageManager::Xbps => self.executor.run("xbps-query", &["-l"]).await,
            PackageManager::Emerge => self.executor.run("qlist", &["-I"]).await,
            PackageManager::Nix => self.executor.run("nix-env", &["-q"]).await,
            PackageManager::Brew => self.executor.run("brew", &["list"]).await,
        }
    }
}

impl<'a> IntoCommand for PackageListInstalledBuilder<'a> {
    fn build_str(&self) -> String {
        if let Some(mgr) = self.manager {
            match mgr {
                PackageManager::Apt => "dpkg -l".to_string(),
                PackageManager::Dnf => "rpm -qa".to_string(),
                PackageManager::Yum => "rpm -qa".to_string(),
                PackageManager::Apk => "apk info".to_string(),
                PackageManager::Pacman => "pacman -Q".to_string(),
                PackageManager::Zypper => "rpm -qa".to_string(),
                PackageManager::Xbps => "xbps-query -l".to_string(),
                PackageManager::Emerge => "qlist -I".to_string(),
                PackageManager::Nix => "nix-env -q".to_string(),
                PackageManager::Brew => "brew list".to_string(),
            }
        } else {
            let script = sh!(
                if cmd("command", "-v", "dpkg").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("dpkg", "-l");
                } else if cmd("command", "-v", "rpm").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("rpm", "-qa");
                } else if cmd("command", "-v", "apk").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("apk", "info");
                } else if cmd("command", "-v", "pacman").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("pacman", "-Q");
                } else if cmd("command", "-v", "xbps-query").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("xbps-query", "-l");
                } else if cmd("command", "-v", "qlist").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("qlist", "-I");
                } else if cmd("command", "-v", "nix-env").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("nix-env", "-q");
                } else if cmd("command", "-v", "brew").stdout(crate::exec::script::dsl::OutputTarget::Null) {
                    cmd("brew", "list");
                } else {
                    echo("No supported package manager found")
                        .stderr(crate::exec::script::dsl::OutputTarget::StandardError);
                    cmd("exit", "1");
                }
            );
            script.build_str()
        }
    }
}
