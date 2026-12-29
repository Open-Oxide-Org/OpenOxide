//! Packages whose removal would take the host, the way into it, or the panel's runtime with it.

use host_tasks::{NamePattern, ProtectedMatch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matcher {
    Exact(&'static str),
    Prefix(&'static str),
    Suffix(&'static str),
}

impl Matcher {
    fn matches(self, name: &str) -> bool {
        match self {
            Self::Exact(text) => name == text,
            Self::Prefix(text) => name.starts_with(text),
            Self::Suffix(text) => name.ends_with(text),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtectedGroup {
    System,
    Libc,
    Secure,
    PackageTools,
    Boot,
    Network,
    Runtime,
}

use Matcher::{Exact, Prefix, Suffix};

impl ProtectedGroup {
    pub const ALL: [Self; 7] = [
        Self::System,
        Self::Libc,
        Self::Secure,
        Self::PackageTools,
        Self::Boot,
        Self::Network,
        Self::Runtime,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "the base system",
            Self::Libc => "the C library and shell",
            Self::Secure => "SSH and TLS",
            Self::PackageTools => "package management",
            Self::Boot => "booting",
            Self::Network => "networking",
            Self::Runtime => "the container runtime or the panel's agent",
        }
    }

    const fn matchers(self) -> &'static [Matcher] {
        match self {
            Self::System => &[
                Prefix("systemd"),
                Prefix("libsystemd"),
                Prefix("udev"),
                Prefix("dbus"),
                Exact("init"),
                Exact("base-files"),
                Exact("filesystem"),
                Exact("setup"),
                Prefix("util-linux"),
                Exact("mount"),
                Exact("login"),
                Exact("passwd"),
                Exact("shadow-utils"),
                Prefix("pam"),
                Prefix("libpam"),
            ],
            Self::Libc => &[
                Prefix("libc6"),
                Exact("libc-bin"),
                Prefix("glibc"),
                Exact("bash"),
                Exact("dash"),
                Prefix("coreutils"),
                Prefix("sudo"),
                Exact("tar"),
                Exact("gzip"),
                Exact("grep"),
                Exact("sed"),
                Exact("findutils"),
            ],
            Self::Secure => &[
                Prefix("openssh"),
                Exact("sshd"),
                Prefix("openssl"),
                Prefix("libssl"),
                Prefix("ca-certificates"),
                Prefix("crypto-policies"),
            ],
            Self::PackageTools => &[
                Prefix("apt"),
                Prefix("dpkg"),
                Prefix("dnf"),
                Prefix("libdnf"),
                Prefix("rpm"),
                Exact("yum"),
                Suffix("-release"),
                Suffix("-keyring"),
                Exact("python3"),
                Exact("python3-libs"),
            ],
            Self::Boot => &[
                Prefix("linux-image"),
                Prefix("linux-modules"),
                Prefix("kernel"),
                Prefix("grub"),
                Prefix("shim"),
                Prefix("dracut"),
                Prefix("initramfs-tools"),
            ],
            Self::Network => &[
                Prefix("networkmanager"),
                Prefix("network-manager"),
                Prefix("netplan"),
                Prefix("ifupdown"),
                Prefix("iproute"),
                Prefix("iptables"),
                Prefix("nftables"),
                Exact("ufw"),
                Exact("firewalld"),
                Prefix("cloud-init"),
                Exact("qemu-guest-agent"),
            ],
            // `docker*` also catches harmless names such as `dockerize`; refusing is the safe side.
            Self::Runtime => &[
                Prefix("docker"),
                Prefix("moby"),
                Prefix("containerd"),
                Exact("runc"),
                Prefix("podman"),
                Prefix("openoxide"),
            ],
        }
    }
}

/// Why `name` (with or without `:arch`) may not be removed.
pub fn protection(name: &str) -> Option<ProtectedGroup> {
    let name = name.split_once(':').map_or(name, |(name, _)| name).to_ascii_lowercase();
    ProtectedGroup::ALL
        .into_iter()
        .find(|group| group.matchers().iter().any(|matcher| matcher.matches(&name)))
}

/// The whole list, for a host that checks a package change itself.
pub fn rules() -> Vec<ProtectedMatch> {
    ProtectedGroup::ALL
        .into_iter()
        .flat_map(|group| {
            group.matchers().iter().map(move |matcher| ProtectedMatch {
                pattern: match *matcher {
                    Exact(text) => NamePattern::Exact(text.to_string()),
                    Prefix(text) => NamePattern::Prefix(text.to_string()),
                    Suffix(text) => NamePattern::Suffix(text.to_string()),
                },
                group: group.label().to_string(),
            })
        })
        .collect()
}
