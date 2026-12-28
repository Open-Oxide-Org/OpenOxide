use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use curve25519_dalek::MontgomeryPoint;
use zeroize::Zeroizing;

use crate::exec::{CommandExecutor, ExecResult};

use super::cli::{WireGuardKeyAction, WireGuardKeyCommand};

pub struct WireGuardKeyBuilder<'a> {
    executor: &'a CommandExecutor,
}

impl<'a> WireGuardKeyBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor) -> Self {
        Self { executor }
    }

    pub async fn generate(self) -> ExecResult<String> {
        Ok(
            WireGuardKeyCommand::new(self.executor, WireGuardKeyAction::GeneratePrivate)
                .run()
                .await?
                .stdout_trimmed()
                .to_owned(),
        )
    }

    pub async fn generate_preshared(self) -> ExecResult<String> {
        Ok(
            WireGuardKeyCommand::new(self.executor, WireGuardKeyAction::GeneratePreshared)
                .run()
                .await?
                .stdout_trimmed()
                .to_owned(),
        )
    }

    pub async fn public_from_private(self, private_key: &str) -> ExecResult<String> {
        Ok(
            WireGuardKeyCommand::new(self.executor, WireGuardKeyAction::DerivePublic)
                .run_with_stdin(private_key)
                .await?
                .stdout_trimmed()
                .to_owned(),
        )
    }
}

/// A base64 X25519 private key, wiped on drop and never printed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct WireGuardPrivateKey(Zeroizing<String>);

impl WireGuardPrivateKey {
    /// The key itself, for writing it into a configuration.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The public key, or `None` when this is not a 32 byte base64 key.
    pub fn public_key(&self) -> Option<String> {
        let decoded = Zeroizing::new(STANDARD.decode(self.expose()).ok()?);
        let bytes = Zeroizing::new(<[u8; 32]>::try_from(decoded.as_slice()).ok()?);
        Some(STANDARD.encode(MontgomeryPoint::mul_base_clamped(*bytes).to_bytes()))
    }
}

impl fmt::Debug for WireGuardPrivateKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WireGuardPrivateKey([redacted])")
    }
}

impl From<String> for WireGuardPrivateKey {
    fn from(value: String) -> Self {
        Self(Zeroizing::new(value))
    }
}

impl From<&str> for WireGuardPrivateKey {
    fn from(value: &str) -> Self {
        Self::from(value.to_owned())
    }
}

/// A key pair made in this process, so no private key ever crosses a command's output.
#[derive(Debug, Clone)]
pub struct WireGuardKeypair {
    pub private_key: WireGuardPrivateKey,
    pub public_key: String,
}

impl WireGuardKeypair {
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = Zeroizing::new([0u8; 32]);
        getrandom::fill(bytes.as_mut())?;
        // Clamped as `wg genkey` does.
        bytes[0] &= 248;
        bytes[31] &= 127;
        bytes[31] |= 64;
        let public_key = STANDARD.encode(MontgomeryPoint::mul_base_clamped(*bytes).to_bytes());
        Ok(Self {
            private_key: WireGuardPrivateKey::from(STANDARD.encode(bytes.as_ref())),
            public_key,
        })
    }
}
