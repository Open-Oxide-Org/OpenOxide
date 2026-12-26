//! Typed values for the `docker service update` flags that take `key=value,...` lists.
//!
//! Docker reads those lists as CSV, so every constructor returns `None` for text that could
//! smuggle in another field.

use crate::docker::core::Protocol;

/// How a published port reaches the service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PublishMode {
    /// Every swarm node answers on the port through the routing mesh.
    #[default]
    Ingress,
    /// Only the node running the task answers.
    Host,
}

impl PublishMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ingress => "ingress",
            Self::Host => "host",
        }
    }
}

/// `--publish-add` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublishedPort {
    published: u16,
    target: u16,
    protocol: Protocol,
    mode: PublishMode,
}

impl PublishedPort {
    /// TCP through the routing mesh.
    pub fn new(published: u16, target: u16) -> Option<Self> {
        (published != 0 && target != 0).then_some(Self {
            published,
            target,
            protocol: Protocol::Tcp,
            mode: PublishMode::Ingress,
        })
    }

    pub fn protocol(mut self, protocol: Protocol) -> Self {
        self.protocol = protocol;
        self
    }

    pub fn mode(mut self, mode: PublishMode) -> Self {
        self.mode = mode;
        self
    }

    pub(super) fn value(&self) -> String {
        format!(
            "published={},target={},protocol={},mode={}",
            self.published,
            self.target,
            self.protocol,
            self.mode.as_str()
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServiceMountKind {
    Volume,
    Bind,
    Tmpfs,
}

/// `--mount-add` value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceMount {
    kind: ServiceMountKind,
    source: Option<String>,
    target: MountTarget,
    read_only: bool,
}

impl ServiceMount {
    pub fn volume(name: impl Into<String>, target: MountTarget) -> Option<Self> {
        let name = name.into();
        is_name(&name).then_some(Self::of(ServiceMountKind::Volume, Some(name), target))
    }

    /// A host path, which must exist on every node the task can land on.
    pub fn bind(source: impl Into<String>, target: MountTarget) -> Option<Self> {
        let source = source.into();
        is_absolute_path(&source).then_some(Self::of(ServiceMountKind::Bind, Some(source), target))
    }

    pub fn tmpfs(target: MountTarget) -> Self {
        Self::of(ServiceMountKind::Tmpfs, None, target)
    }

    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    fn of(kind: ServiceMountKind, source: Option<String>, target: MountTarget) -> Self {
        Self {
            kind,
            source,
            target,
            read_only: false,
        }
    }

    pub(super) fn value(&self) -> String {
        let kind = match self.kind {
            ServiceMountKind::Volume => "volume",
            ServiceMountKind::Bind => "bind",
            ServiceMountKind::Tmpfs => "tmpfs",
        };
        let mut value = format!("type={kind}");
        if let Some(source) = &self.source {
            value.push_str(&format!(",source={source}"));
        }
        value.push_str(&format!(",target={}", self.target.as_str()));
        if self.read_only {
            value.push_str(",readonly");
        }
        value
    }
}

/// An absolute path inside the container; also how `--mount-rm` names a mount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountTarget(String);

impl MountTarget {
    pub fn new(path: impl Into<String>) -> Option<Self> {
        let path = path.into();
        is_absolute_path(&path).then_some(Self(path))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The name of a swarm config or secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayloadName(String);

impl PayloadName {
    pub fn new(name: impl Into<String>) -> Option<Self> {
        let name = name.into();
        is_name(&name).then_some(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `--config-add` / `--secret-add` value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayloadMount {
    source: PayloadName,
    target: Option<String>,
    uid: Option<u32>,
    gid: Option<u32>,
    mode: Option<u32>,
}

impl PayloadMount {
    /// Mounted where Docker puts it by default.
    pub fn new(source: PayloadName) -> Self {
        Self {
            source,
            target: None,
            uid: None,
            gid: None,
            mode: None,
        }
    }

    /// A file name or an absolute path.
    pub fn target(mut self, target: impl Into<String>) -> Option<Self> {
        let target = target.into();
        if !is_name(&target) && !is_absolute_path(&target) {
            return None;
        }
        self.target = Some(target);
        Some(self)
    }

    pub fn owner(mut self, uid: u32, gid: u32) -> Self {
        self.uid = Some(uid);
        self.gid = Some(gid);
        self
    }

    /// Permission bits such as `0o400`; anything above `0o777` is dropped.
    pub fn mode(mut self, mode: u32) -> Self {
        self.mode = Some(mode & 0o777);
        self
    }

    pub(super) fn value(&self) -> String {
        let mut value = format!("source={}", self.source.as_str());
        if let Some(target) = &self.target {
            value.push_str(&format!(",target={target}"));
        }
        if let Some(uid) = self.uid {
            value.push_str(&format!(",uid={uid}"));
        }
        if let Some(gid) = self.gid {
            value.push_str(&format!(",gid={gid}"));
        }
        if let Some(mode) = self.mode {
            value.push_str(&format!(",mode=0{mode:o}"));
        }
        value
    }
}

/// `--placement-pref-add` / `--placement-pref-rm` value: spread tasks across a label's values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpreadPreference(String);

impl SpreadPreference {
    pub fn node_label(label: impl AsRef<str>) -> Option<Self> {
        Self::of("node.labels", label.as_ref())
    }

    pub fn engine_label(label: impl AsRef<str>) -> Option<Self> {
        Self::of("engine.labels", label.as_ref())
    }

    fn of(scope: &str, label: &str) -> Option<Self> {
        is_name(label).then(|| Self(format!("{scope}.{label}")))
    }

    pub(super) fn value(&self) -> String {
        format!("spread={}", self.0)
    }
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn is_absolute_path(path: &str) -> bool {
    path.starts_with('/') && !path.chars().any(|c| c == ',' || c == '"' || c.is_control())
}
