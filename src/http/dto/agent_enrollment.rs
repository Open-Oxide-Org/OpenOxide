use laravel::prelude::*;
use serde::{Deserialize, Serialize};

/// The machines an `openoxide-host` is built for.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum HostArch {
    #[serde(rename = "x86_64")]
    X86_64,
    Aarch64,
}

impl HostArch {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

/// Open to anyone: the handler authorizes by the token itself.
#[laravel::input]
#[validate(anyone)]
pub struct EnrollAgent {
    #[validate(required, max_length(128))]
    pub token: String,
    pub arch: HostArch,
}

#[laravel::query]
pub struct AgentBinary {
    #[default]
    pub arch: String,
}

/// Everything a host installs, as `NAME=value` lines a shell can read without a JSON parser.
pub struct EnrollmentBundle<'a> {
    pub env: &'a str,
    pub unit: &'a str,
    pub ca_cert: &'a str,
    pub cert: &'a str,
    pub key: &'a str,
    pub sha256: &'a str,
    pub agent_token: &'a str,
}

impl EnrollmentBundle<'_> {
    pub fn render(&self) -> String {
        use base64::Engine;
        let encode = |value: &str| base64::engine::general_purpose::STANDARD.encode(value);
        [
            ("ENV", encode(self.env)),
            ("UNIT", encode(self.unit)),
            ("CA", encode(self.ca_cert)),
            ("CERT", encode(self.cert)),
            ("KEY", encode(self.key)),
            ("SHA256", self.sha256.to_string()),
            ("AGENT_TOKEN", self.agent_token.to_string()),
        ]
        .map(|(name, value)| format!("{name}={value}\n"))
        .concat()
    }
}
