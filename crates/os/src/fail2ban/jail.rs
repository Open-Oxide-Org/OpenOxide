use std::fmt;
use std::net::IpAddr;

use ipnet::IpNet;

use super::Fail2banCommandBuilder;
use crate::exec::CommandExecutor;

/// A jail name that is safe as an argument and as an INI section header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JailName(String);

impl JailName {
    pub const MAX_LEN: usize = 64;

    pub fn parse(name: &str) -> Option<Self> {
        let starts_well = name.starts_with(|c: char| c.is_ascii_alphanumeric());
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
        // `DEFAULT` would turn a jail override into one for every jail.
        (starts_well
            && name.len() <= Self::MAX_LEN
            && name.chars().all(allowed)
            && !name.eq_ignore_ascii_case("default"))
        .then(|| Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JailName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JailProperty {
    BanTime,
    FindTime,
    MaxRetry,
    IgnoreIp,
    Actions,
}

impl JailProperty {
    pub const fn name(self) -> &'static str {
        match self {
            Self::BanTime => "bantime",
            Self::FindTime => "findtime",
            Self::MaxRetry => "maxretry",
            Self::IgnoreIp => "ignoreip",
            Self::Actions => "actions",
        }
    }
}

pub struct JailBuilder<'a> {
    executor: &'a CommandExecutor,
    name: JailName,
}

impl<'a> JailBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, name: JailName) -> Self {
        Self { executor, name }
    }

    fn command(&self, verb: &str, args: &[&str]) -> Fail2banCommandBuilder<'a> {
        let mut all = vec![verb.to_string(), self.name.0.clone()];
        all.extend(args.iter().map(ToString::to_string));
        Fail2banCommandBuilder::new(self.executor, all)
    }

    pub fn status(&self) -> Fail2banCommandBuilder<'a> {
        self.command("status", &[])
    }

    pub fn get(&self, property: JailProperty) -> Fail2banCommandBuilder<'a> {
        self.command("get", &[property.name()])
    }

    pub fn banned_with_time(&self) -> Fail2banCommandBuilder<'a> {
        self.command("get", &["banip", "--with-time"])
    }

    pub fn ban(&self, ip: IpAddr) -> Fail2banCommandBuilder<'a> {
        self.command("set", &["banip", &ip.to_string()])
    }

    /// Takes a block as well, since fail2ban holds whatever it was told to ban.
    pub fn unban(&self, target: IpNet) -> Fail2banCommandBuilder<'a> {
        let text = if target.prefix_len() == target.max_prefix_len() {
            target.addr().to_string()
        } else {
            target.to_string()
        };
        self.command("set", &["unbanip", &text])
    }

    /// Lasts until fail2ban restarts; the override file is what survives that.
    pub fn add_ignore(&self, ip: IpAddr) -> Fail2banCommandBuilder<'a> {
        self.command("set", &["addignoreip", &ip.to_string()])
    }
}
