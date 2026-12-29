//! Units whose loss would cut off the host, the way into it, or the panel.

use os::service::UnitName;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    Ssh,
    Agent,
    Panel,
    Docker,
    Network,
    Systemd,
    MessageBus,
    /// Starting it shuts the host down or drops it to a rescue shell.
    Power,
}

impl Protection {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ssh => "the SSH server",
            Self::Agent => "the OpenOxide agent",
            Self::Panel => "the panel",
            Self::Docker => "Docker",
            Self::Network => "networking or the firewall",
            Self::Systemd => "part of systemd",
            Self::MessageBus => "the system message bus",
            Self::Power => "a power or rescue unit",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, laravel::prelude::Enum)]
#[serde(rename_all = "snake_case")]
pub enum UnitAction {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

const EXACT: [(&str, Protection); 20] = [
    ("ssh", Protection::Ssh),
    ("sshd", Protection::Ssh),
    ("openoxide-host", Protection::Agent),
    ("openoxide-host-rollback", Protection::Agent),
    ("openoxide", Protection::Panel),
    ("openoxide-panel", Protection::Panel),
    ("docker", Protection::Docker),
    ("containerd", Protection::Docker),
    ("NetworkManager", Protection::Network),
    ("networking", Protection::Network),
    ("network", Protection::Network),
    ("wpa_supplicant", Protection::Network),
    ("dhcpcd", Protection::Network),
    ("ufw", Protection::Network),
    ("firewalld", Protection::Network),
    ("nftables", Protection::Network),
    ("iptables", Protection::Network),
    ("netfilter-persistent", Protection::Network),
    ("dbus", Protection::MessageBus),
    ("dbus-broker", Protection::MessageBus),
];

const POWER: [&str; 7] = [
    "systemd-poweroff",
    "systemd-reboot",
    "systemd-halt",
    "systemd-kexec",
    "systemd-soft-reboot",
    "rescue",
    "emergency",
];

/// Why `name` is critical; `panel_unit` is what this installation calls the panel.
pub fn protection_of(name: &str, panel_unit: &str) -> Option<Protection> {
    let unit = name.rsplit_once('.').map_or(name, |(unit, _)| unit);
    // `ssh@3.service` and `wg-quick@wg0.service` are instances of what they are named for.
    let base = unit.split_once('@').map_or(unit, |(base, _)| base);
    if POWER.contains(&base) {
        return Some(Protection::Power);
    }
    if base == panel_unit.trim_end_matches(".service") {
        return Some(Protection::Panel);
    }
    if base.starts_with("systemd-") {
        return Some(Protection::Systemd);
    }
    if base == "wg-quick" {
        return Some(Protection::Network);
    }
    EXACT
        .iter()
        .find_map(|(known, protection)| (*known == base).then_some(*protection))
}

/// The protection of a unit under any of its names, so an alias cannot get round it.
pub fn protection_of_any<'a>(names: impl IntoIterator<Item = &'a str>, panel_unit: &str) -> Option<Protection> {
    names.into_iter().find_map(|name| protection_of(name, panel_unit))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// Allowed once the person has read the warning.
    NeedsAcknowledgement(String),
    Refused(String),
}

pub fn verdict(action: UnitAction, unit: &UnitName, protection: Option<Protection>) -> Verdict {
    let Some(protection) = protection else {
        return Verdict::Allowed;
    };
    let why = format!("{} is {}", unit.as_str(), protection.label());
    match (action, protection) {
        (UnitAction::Stop | UnitAction::Disable, _) => {
            Verdict::Refused(format!("{why}, so the panel will not stop or disable it."))
        }
        (UnitAction::Start | UnitAction::Restart, Protection::Power) => {
            Verdict::Refused(format!("{why}, so the panel will not start it."))
        }
        (UnitAction::Restart, _) => {
            Verdict::NeedsAcknowledgement(format!("{why}. Restarting it can cut off access to this server."))
        }
        (UnitAction::Start | UnitAction::Reload | UnitAction::Enable, _) => Verdict::Allowed,
    }
}
