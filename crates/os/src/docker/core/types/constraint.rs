//! Swarm placement constraints (`node.role==worker`).

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstraintOperator {
    Equals,
    NotEquals,
}

impl ConstraintOperator {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equals => "==",
            Self::NotEquals => "!=",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstraintKey {
    NodeId,
    NodeHostname,
    NodeRole,
    PlatformOs,
    PlatformArch,
    /// Node and engine labels, and anything else Docker may accept.
    Other(String),
}

impl ConstraintKey {
    pub fn as_str(&self) -> &str {
        match self {
            Self::NodeId => "node.id",
            Self::NodeHostname => "node.hostname",
            Self::NodeRole => "node.role",
            Self::PlatformOs => "node.platform.os",
            Self::PlatformArch => "node.platform.arch",
            Self::Other(key) => key,
        }
    }

    fn parse(key: &str) -> Self {
        [
            Self::NodeId,
            Self::NodeHostname,
            Self::NodeRole,
            Self::PlatformOs,
            Self::PlatformArch,
        ]
        .into_iter()
        .find(|known| known.as_str() == key)
        .unwrap_or_else(|| Self::Other(key.to_owned()))
    }
}

/// One placement constraint; displays in the spelling written to the stack file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constraint {
    pub key: ConstraintKey,
    pub operator: ConstraintOperator,
    pub value: String,
}

impl Constraint {
    pub fn equals(key: ConstraintKey, value: impl Into<String>) -> Self {
        Self {
            key,
            operator: ConstraintOperator::Equals,
            value: value.into(),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (position, operator) = [ConstraintOperator::Equals, ConstraintOperator::NotEquals]
            .into_iter()
            .filter_map(|operator| text.find(operator.as_str()).map(|position| (position, operator)))
            .min_by_key(|(position, _)| *position)?;
        Some(Self {
            key: ConstraintKey::parse(text[..position].trim()),
            operator,
            value: text[position + 2..].trim().to_owned(),
        })
    }

    /// Whether this narrows which node runs the task. A platform does not: it says what the node
    /// must be, so data still has to be pinned somewhere.
    pub fn chooses_node(&self) -> bool {
        !matches!(self.key, ConstraintKey::PlatformOs | ConstraintKey::PlatformArch)
    }

    /// Whether no task can satisfy both this and `key == value`. Swarm compares ignoring case.
    pub fn contradicts(&self, key: &ConstraintKey, value: &str) -> bool {
        self.key == *key && (self.operator == ConstraintOperator::Equals) != self.value.eq_ignore_ascii_case(value)
    }
}

impl fmt::Display for Constraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}", self.key.as_str(), self.operator.as_str(), self.value)
    }
}

/// `^(node|engine)\.[A-Za-z0-9_.\-]+\s*(==|!=)\s*\S+$` without shell metacharacters.
pub fn valid_constraint(constraint: &str) -> bool {
    let Some(position) = constraint.find("==").or_else(|| constraint.find("!=")) else {
        return false;
    };
    let (key, value) = (constraint[..position].trim(), constraint[position + 2..].trim());
    let key_ok = (key.starts_with("node.") || key.starts_with("engine."))
        && key.split_once('.').is_some_and(|(_, rest)| !rest.is_empty())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let value_ok = !value.is_empty()
        && !value.contains(char::is_whitespace)
        && !value.contains(['=', '!'])
        && !value
            .chars()
            .any(|c| ";|&$`<>()'\"\\{}*?~#".contains(c) || c.is_control());
    key_ok && value_ok
}
