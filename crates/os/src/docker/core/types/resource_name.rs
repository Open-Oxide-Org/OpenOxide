//! Names Docker accepts for the objects a user can name.

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("use letters, digits, `_`, `.` and `-`, starting with a letter or digit")]
pub struct NameError;

fn check(name: &str, shortest: usize) -> Result<String, NameError> {
    let valid = name.len() >= shortest
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    valid.then(|| name.to_owned()).ok_or(NameError)
}

macro_rules! resource_name {
    ($(#[$doc:meta])* $name:ident, $shortest:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = NameError;

            fn from_str(name: &str) -> Result<Self, Self::Err> {
                check(name, $shortest).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

resource_name!(
    /// Docker refuses a one-character volume name.
    VolumeName,
    2
);
resource_name!(NetworkName, 1);
