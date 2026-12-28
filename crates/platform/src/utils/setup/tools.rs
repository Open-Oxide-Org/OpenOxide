//! The tools `openoxide-host` and the panel run on a managed host, installed straight onto it.

use crate::utils::{
    exec::{
        CommandExecutor, ExecResult,
        script::{IntoCommand, ScriptPipeline, ShellIR, sh},
    },
    os::OsCli,
};

pub const NIXPACKS_VERSION: &str = "1.41.0";
/// Also the tag of the BuildKit frontend that reads the plan this CLI writes.
pub const RAILPACK_VERSION: &str = "0.15.4";
pub const PACK_VERSION: &str = "0.39.1";
const TOOL_DIR: &str = "/usr/local/bin";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostTool {
    Curl,
    Git,
    Ssh,
    Openssl,
    Tar,
    Unzip,
    Rclone,
    Nixpacks,
    Railpack,
    Pack,
}

impl HostTool {
    /// Distribution packages every setup needs before anything else runs.
    pub const REQUIRED: [Self; 6] = [Self::Curl, Self::Git, Self::Ssh, Self::Openssl, Self::Tar, Self::Unzip];
    /// Needed by backups and some build strategies; a host without them still deploys.
    pub const OPTIONAL: [Self; 4] = [Self::Rclone, Self::Nixpacks, Self::Railpack, Self::Pack];

    pub const fn program(self) -> &'static str {
        match self {
            Self::Curl => "curl",
            Self::Git => "git",
            Self::Ssh => "ssh",
            Self::Openssl => "openssl",
            Self::Tar => "tar",
            Self::Unzip => "unzip",
            Self::Rclone => "rclone",
            Self::Nixpacks => "nixpacks",
            Self::Railpack => "railpack",
            Self::Pack => "pack",
        }
    }

    /// The tool `openoxide-host` refused to run because it is not on the host.
    pub fn from_missing(error: &str) -> Option<Self> {
        Self::REQUIRED
            .into_iter()
            .chain(Self::OPTIONAL)
            .find(|tool| error.ends_with(&format!("spawn: `{}` not found", tool.program())))
    }

    /// Script steps that install the tool unless the host already has it.
    pub fn install_steps(self, os: &OsCli<'_>) -> Vec<ShellIR> {
        let program = self.program();
        let announce = format!("==> Installing {program}...");
        let install = match self {
            Self::Nixpacks => self.download_steps(os, nixpacks_url("x86_64"), nixpacks_url("aarch64")),
            Self::Railpack => self.download_steps(os, railpack_url("x86_64"), railpack_url("arm64")),
            Self::Pack => sh!(os.pack_installer(PACK_VERSION);),
            Self::Ssh => sh!(if os.has_command("apt-get") {
                os.package("openssh-client").install().update(true).yes(true);
            } else if os.has_command("apk") {
                os.package("openssh-client").install().yes(true);
            } else if os.has_command("pacman") {
                os.package("openssh").install().yes(true);
            } else {
                os.package("openssh-clients").install().yes(true);
            }),
            // RHEL and its rebuilds only carry rclone in EPEL.
            Self::Rclone => sh!(if !raw!(os.package("rclone").install().update(true).yes(true)) {
                os.package("epel-release").install().yes(true);
                os.package("rclone").install().yes(true);
            }),
            Self::Curl => sh!(
                os.package("ca-certificates").install().update(true).yes(true);
                os.package("curl").install().yes(true);
            ),
            Self::Git | Self::Openssl | Self::Tar | Self::Unzip => sh!(
                os.package(program).install().update(true).yes(true);
            ),
        };
        sh!(if !os.has_command(program) {
            echo(announce);
            ir!(install);
        })
    }

    fn download_steps(self, os: &OsCli<'_>, amd64: String, arm64: String) -> Vec<ShellIR> {
        let member = self.program();
        let unsupported = format!("{member} has no build for this CPU architecture");
        sh!(
            let _openoxide_tool_arch = capture_stdout! {
                cmd("uname", "-m");
            };
            if cmd("test", _openoxide_tool_arch, "=", "x86_64") {
                ir!(os.tarball_installer(amd64.as_str(), TOOL_DIR).member(member));
            } else if cmd("test", _openoxide_tool_arch, "=", "aarch64") {
                ir!(os.tarball_installer(arm64.as_str(), TOOL_DIR).member(member));
            } else if cmd("test", _openoxide_tool_arch, "=", "arm64") {
                ir!(os.tarball_installer(arm64.as_str(), TOOL_DIR).member(member));
            } else {
                echo(unsupported);
                cmd("false");
            }
        )
    }

    /// Installs the tool over `executor`, which must be able to run scripts, unless it is there.
    pub async fn ensure(self, executor: &CommandExecutor) -> ExecResult<()> {
        let os = OsCli::new(executor);
        if os
            .has_command(self.program())
            .run()
            .await
            .is_ok_and(|out| out.success())
        {
            return Ok(());
        }
        let mut script = sh!(cmd("set", "-e"););
        script.extend(self.install_steps(&os));
        ScriptPipeline::new().cmd(script).execute(executor).await.map(drop)
    }
}

fn nixpacks_url(arch: &str) -> String {
    format!(
        "https://github.com/railwayapp/nixpacks/releases/download/v{NIXPACKS_VERSION}/nixpacks-v{NIXPACKS_VERSION}-{arch}-unknown-linux-musl.tar.gz"
    )
}

fn railpack_url(arch: &str) -> String {
    format!(
        "https://github.com/railwayapp/railpack/releases/download/v{RAILPACK_VERSION}/railpack-v{RAILPACK_VERSION}-{arch}-unknown-linux-musl.tar.gz"
    )
}

#[cfg(test)]
#[path = "tools_test.rs"]
mod tests;
