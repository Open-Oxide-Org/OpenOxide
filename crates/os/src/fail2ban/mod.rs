//! Typed `fail2ban-client` calls and the parsers for what it prints (0.11, 1.0 and 1.1).

use crate::exec::{CommandExecutor, ScriptPipeline};

mod command;
mod config;
mod jail;
mod parse;

pub use command::Fail2banCommandBuilder;
pub use config::{JAIL_OVERRIDE_PATH, is_ignore_entry, jail_override};
pub use jail::{JailBuilder, JailName, JailProperty};
pub use parse::{
    BanExpiry, JailSnapshot, JailStatus, LogSource, parse_actions, parse_affected, parse_banned_times,
    parse_ignore_list, parse_jail_list, parse_jail_snapshots, parse_jail_status, parse_version,
};

pub const FAIL2BAN_CLIENT: &str = "fail2ban-client";
pub const FAIL2BAN_SERVICE: &str = "fail2ban";

pub struct Fail2banCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> Fail2banCli<'a> {
    fn command(&self, args: &[&str]) -> Fail2banCommandBuilder<'a> {
        Fail2banCommandBuilder::new(self.executor, args.iter().map(ToString::to_string).collect())
    }

    pub fn version(&self) -> Fail2banCommandBuilder<'a> {
        self.command(&["--version"])
    }

    /// Exits non-zero while the server is not running.
    pub fn ping(&self) -> Fail2banCommandBuilder<'a> {
        self.command(&["ping"])
    }

    pub fn status(&self) -> Fail2banCommandBuilder<'a> {
        self.command(&["status"])
    }

    /// Checks the configuration on disk without touching the running server.
    pub fn test_config(&self) -> Fail2banCommandBuilder<'a> {
        self.command(&["-t"])
    }

    pub fn jail(&self, name: JailName) -> JailBuilder<'a> {
        JailBuilder::new(self.executor, name)
    }

    /// Status, ignore list and ban times of every jail in one script, for one round trip.
    pub fn snapshot_of(&self, jails: &[JailName]) -> ScriptPipeline {
        jails.iter().fold(ScriptPipeline::new(), |script, name| {
            let jail = self.jail(name.clone());
            script
                .cmd(jail.status())
                .cmd(jail.get(JailProperty::IgnoreIp))
                // 0.11 cannot print the time of a permanent ban and exits non-zero.
                .cmd(jail.banned_with_time())
                .or("true")
        })
    }
}
