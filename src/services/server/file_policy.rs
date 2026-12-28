//! What the file manager may do with a path. Pure: nothing here touches a host.
//!
//! The whole filesystem is browsable by those who administer the server. This module only keeps a
//! single click from breaking the host, and says where care is needed.

use serde::Serialize;

use super::files::FileError;

/// Folders whose loss takes the host or the panel down, beyond the children of `/`.
const CRITICAL: &[&str] = &[
    "/boot/efi",
    "/etc/fstab",
    "/etc/group",
    "/etc/openoxide",
    "/etc/passwd",
    "/etc/shadow",
    "/etc/ssh",
    "/etc/sudoers",
    "/etc/systemd",
    "/opt/openoxide",
    "/usr/bin",
    "/usr/lib",
    "/usr/lib64",
    "/usr/local",
    "/usr/sbin",
    "/usr/share",
    "/var/lib",
    "/var/lib/docker",
    "/var/lib/docker/volumes",
    "/var/lib/openoxide",
    "/var/log",
];

/// Why a path deserves a second look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathWarning {
    /// `/proc`, `/sys` and `/dev`: the kernel's view, not files on disk. Read only.
    Kernel,
    Secrets,
    System,
    PanelData,
    DockerData,
}

/// An absolute path without `.`, `..` or empty components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn parse(path: &str) -> Result<Self, FileError> {
        let invalid = || FileError::Invalid("Enter an absolute path without `.` or `..`.".into());
        if !path.starts_with('/') || path.contains('\0') || path.len() > 4096 {
            return Err(invalid());
        }
        let mut parts = Vec::new();
        for part in path.split('/').filter(|part| !part.is_empty()) {
            if part == "." || part == ".." {
                return Err(invalid());
            }
            parts.push(part);
        }
        Ok(Self(format!("/{}", parts.join("/"))))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The containing folder and the name in it; `None` for `/`.
    pub fn split(&self) -> Option<(&str, &str)> {
        let (parent, name) = self.0.rsplit_once('/')?;
        (!name.is_empty()).then_some((if parent.is_empty() { "/" } else { parent }, name))
    }

    pub fn join(&self, name: &EntryName) -> Self {
        Self(format!("{}/{}", self.0.trim_end_matches('/'), name.0))
    }

    fn within(&self, folder: &str) -> bool {
        self.0
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    pub fn warning(&self) -> Option<PathWarning> {
        let any = |folders: &[&str]| folders.iter().any(|folder| self.within(folder));
        if any(&["/proc", "/sys", "/dev"]) {
            Some(PathWarning::Kernel)
        } else if any(&[
            "/root",
            "/etc/shadow",
            "/etc/gshadow",
            "/etc/ssl/private",
            "/etc/wireguard",
        ]) || self.0.split('/').any(|part| part == ".ssh" || part == ".gnupg")
        {
            Some(PathWarning::Secrets)
        } else if any(&["/etc/openoxide", "/var/lib/openoxide", "/opt/openoxide"]) {
            Some(PathWarning::PanelData)
        } else if any(&["/var/lib/docker"]) {
            Some(PathWarning::DockerData)
        } else if any(&["/etc", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib64"]) {
            Some(PathWarning::System)
        } else {
            None
        }
    }

    pub fn ensure_writable(&self) -> Result<(), FileError> {
        if self.warning() == Some(PathWarning::Kernel) {
            return Err(FileError::Protected("/proc, /sys and /dev are read only here.".into()));
        }
        Ok(())
    }

    /// Whether this path may be deleted or renamed.
    pub fn ensure_removable(&self) -> Result<(), FileError> {
        self.ensure_writable()?;
        let top_level = self.split().is_none_or(|(parent, _)| parent == "/");
        if top_level || CRITICAL.contains(&self.as_str()) {
            return Err(FileError::Protected(format!(
                "{} is critical to the host and cannot be deleted or renamed here.",
                self.0
            )));
        }
        Ok(())
    }
}

/// The name of something about to be created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryName(String);

impl EntryName {
    pub fn parse(name: &str) -> Result<Self, FileError> {
        let valid = !name.is_empty()
            && name != "."
            && name != ".."
            && name.len() <= 255
            && !name.contains('/')
            && !name.chars().any(char::is_control);
        valid
            .then(|| Self(name.to_owned()))
            .ok_or_else(|| FileError::Invalid("A name cannot be empty, `.`, `..` or contain `/`.".into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
