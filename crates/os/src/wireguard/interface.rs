use std::collections::HashSet;

use crate::OsCli;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};
use crate::file::FileMode;
use zeroize::Zeroizing;

use super::WireGuardConfig;
use super::cli::{
    WireGuardQuickAction, WireGuardQuickBuilder, WireGuardShowBuilder, WireGuardShowField, WireGuardShowTarget,
    validate_interface_name,
};
use super::config::validate_key;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireGuardHandshake {
    pub public_key: String,
    pub timestamp: Option<i64>,
}

/// Bytes this interface has exchanged with one peer since it came up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireGuardTransfer {
    pub public_key: String,
    pub received: u64,
    pub sent: u64,
}

/// Where a peer was last heard from; `None` before its first packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireGuardEndpoint {
    pub public_key: String,
    pub endpoint: Option<std::net::SocketAddr>,
}

pub struct WireGuardInterfaceBuilder<'a> {
    executor: &'a CommandExecutor,
    name: String,
}

impl<'a> WireGuardInterfaceBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, name: String) -> Self {
        Self { executor, name }
    }

    /// Where `wg-quick@<name>` reads its configuration.
    pub fn config_path(&self) -> String {
        format!("/etc/wireguard/{}.conf", self.name)
    }

    /// The copy [`backup_config`](Self::backup_config) keeps beside the configuration.
    pub fn backup_path(&self) -> String {
        format!("{}.prev", self.config_path())
    }

    /// Replaces the configuration file atomically, owner-only, with the content on stdin so the
    /// private key is never echoed. A running interface is not touched.
    pub async fn write_config(&self, config: &WireGuardConfig) -> ExecResult<()> {
        validate_interface_name(&self.name)?;
        config.validate().map_err(|error| command_error(&error.to_string()))?;
        let os = OsCli::new(self.executor);
        os.dir("/etc/wireguard").create().with_parents().run().await?;
        let rendered = Zeroizing::new(config.render());
        os.file(self.config_path())
            .write_stdin()
            .atomic()
            .mode(FileMode::OwnerReadWrite)
            .execute(rendered.as_bytes())
            .await
    }

    /// Copies the configuration aside on the host, without reading it back. Nothing happens when
    /// there is none.
    pub async fn backup_config(&self) -> ExecResult<()> {
        validate_interface_name(&self.name)?;
        OsCli::new(self.executor)
            .file(self.config_path())
            .copy(self.backup_path())
            .preserve(true)
            .execute()
            .await
            .map(drop)
    }

    /// Moves the backed up configuration back into place.
    pub async fn restore_backup(&self) -> ExecResult<()> {
        validate_interface_name(&self.name)?;
        OsCli::new(self.executor)
            .file(self.backup_path())
            .move_to(self.config_path())
            .force()
            .execute()
            .await
            .map(drop)
    }

    pub async fn delete_backup(&self) -> ExecResult<()> {
        validate_interface_name(&self.name)?;
        OsCli::new(self.executor)
            .file(self.backup_path())
            .delete()
            .run()
            .await
            .map(drop)
    }

    pub async fn delete_config(&self) -> ExecResult<()> {
        validate_interface_name(&self.name)?;
        OsCli::new(self.executor)
            .file(self.config_path())
            .delete()
            .run()
            .await
            .map(drop)
    }

    /// Takes the interface down and deletes its configuration.
    pub async fn remove(self) -> ExecResult<ExecOutput> {
        validate_interface_name(&self.name)?;
        let quick = WireGuardQuickBuilder::new(self.executor, WireGuardQuickAction::Down, self.name.clone())
            .run()
            .await;
        // `wg-quick down` needs the rendered conf; an interface whose conf is already gone would
        // otherwise survive teardown.
        if quick.is_err() {
            let _ = OsCli::new(self.executor)
                .network()
                .link(&self.name)
                .delete()
                .run()
                .await;
        }
        OsCli::new(self.executor).file(self.config_path()).delete().run().await
    }

    pub async fn latest_handshakes(self) -> ExecResult<ExecOutput> {
        validate_interface_name(&self.name)?;
        WireGuardShowBuilder::new(self.executor, WireGuardShowTarget::Interface(self.name.clone()))
            .field(WireGuardShowField::LatestHandshakes)
            .run()
            .await
    }

    pub async fn exists(&self) -> ExecResult<bool> {
        validate_interface_name(&self.name)?;
        match WireGuardShowBuilder::new(self.executor, WireGuardShowTarget::Interface(self.name.clone()))
            .run()
            .await
        {
            Ok(_) => Ok(true),
            Err(crate::exec::ExecError::CommandFailed { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub async fn public_key(&self) -> ExecResult<String> {
        validate_interface_name(&self.name)?;
        let output = WireGuardShowBuilder::new(self.executor, WireGuardShowTarget::Interface(self.name.clone()))
            .field(WireGuardShowField::PublicKey)
            .run()
            .await?;
        Ok(output.stdout.trim().to_owned())
    }

    pub async fn allowed_ips(&self) -> ExecResult<Vec<String>> {
        validate_interface_name(&self.name)?;
        let output = WireGuardShowBuilder::new(self.executor, WireGuardShowTarget::Interface(self.name.clone()))
            .field(WireGuardShowField::AllowedIps)
            .run()
            .await?;
        parse_allowed_ips(&output.stdout)
    }

    pub async fn peer_public_keys(&self) -> ExecResult<Vec<String>> {
        validate_interface_name(&self.name)?;
        let output = WireGuardShowBuilder::new(self.executor, WireGuardShowTarget::Interface(self.name.clone()))
            .field(WireGuardShowField::Peers)
            .run()
            .await?;
        parse_peer_public_keys(&output.stdout)
    }

    pub async fn parsed_handshakes(&self) -> ExecResult<Vec<WireGuardHandshake>> {
        validate_interface_name(&self.name)?;
        let output = WireGuardShowBuilder::new(self.executor, WireGuardShowTarget::Interface(self.name.clone()))
            .field(WireGuardShowField::LatestHandshakes)
            .run()
            .await?;
        parse_handshakes(&output.stdout)
    }

    pub async fn transfers(&self) -> ExecResult<Vec<WireGuardTransfer>> {
        parse_transfers(&self.show(WireGuardShowField::Transfer).await?)
    }

    pub async fn endpoints(&self) -> ExecResult<Vec<WireGuardEndpoint>> {
        parse_endpoints(&self.show(WireGuardShowField::Endpoints).await?)
    }

    pub async fn save_config(&self) -> ExecResult<ExecOutput> {
        validate_interface_name(&self.name)?;
        WireGuardQuickBuilder::new(self.executor, WireGuardQuickAction::Save, self.name.clone())
            .run()
            .await
    }

    async fn show(&self, field: WireGuardShowField) -> ExecResult<String> {
        validate_interface_name(&self.name)?;
        let output = WireGuardShowBuilder::new(self.executor, WireGuardShowTarget::Interface(self.name.clone()))
            .field(field)
            .run()
            .await?;
        Ok(output.stdout)
    }
}

/// `public-key<TAB>value` lines, one per peer.
fn peer_lines(value: &str) -> ExecResult<Vec<(&str, &str)>> {
    let mut keys = HashSet::new();
    value
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (public_key, rest) = line
                .split_once('\t')
                .ok_or_else(|| command_error("invalid WireGuard peer output"))?;
            validate_key(public_key).map_err(|_| command_error("invalid WireGuard peer key"))?;
            if !keys.insert(public_key) {
                return Err(command_error("duplicate WireGuard peer key"));
            }
            Ok((public_key, rest.trim()))
        })
        .collect()
}

fn parse_transfers(value: &str) -> ExecResult<Vec<WireGuardTransfer>> {
    peer_lines(value)?
        .into_iter()
        .map(|(public_key, rest)| {
            let mut fields = rest.split_whitespace().map(str::parse::<u64>);
            let (Some(Ok(received)), Some(Ok(sent)), None) = (fields.next(), fields.next(), fields.next()) else {
                return Err(command_error("invalid WireGuard transfer counters"));
            };
            Ok(WireGuardTransfer {
                public_key: public_key.to_owned(),
                received,
                sent,
            })
        })
        .collect()
}

fn parse_endpoints(value: &str) -> ExecResult<Vec<WireGuardEndpoint>> {
    peer_lines(value)?
        .into_iter()
        .map(|(public_key, rest)| {
            let endpoint = match rest {
                "(none)" => None,
                value => Some(value.parse().map_err(|_| command_error("invalid WireGuard endpoint"))?),
            };
            Ok(WireGuardEndpoint {
                public_key: public_key.to_owned(),
                endpoint,
            })
        })
        .collect()
}

fn parse_handshakes(value: &str) -> ExecResult<Vec<WireGuardHandshake>> {
    let mut keys = HashSet::new();
    value
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (public_key, timestamp) =
                line.split_once('\t')
                    .ok_or_else(|| crate::exec::ExecError::CommandFailed {
                        code: None,
                        stderr: "invalid WireGuard handshake output".into(),
                    })?;
            validate_key(public_key).map_err(|_| command_error("invalid WireGuard peer key"))?;
            if !keys.insert(public_key) {
                return Err(command_error("duplicate WireGuard peer key"));
            }
            let timestamp = timestamp
                .trim()
                .parse::<i64>()
                .map_err(|_| crate::exec::ExecError::CommandFailed {
                    code: None,
                    stderr: "invalid WireGuard handshake timestamp".into(),
                })?;
            if timestamp < 0 {
                return Err(command_error("invalid WireGuard handshake timestamp"));
            }
            Ok(WireGuardHandshake {
                public_key: public_key.to_owned(),
                timestamp: (timestamp > 0).then_some(timestamp),
            })
        })
        .collect()
}

fn parse_allowed_ips(value: &str) -> ExecResult<Vec<String>> {
    let mut routes = HashSet::new();
    let mut parsed = Vec::new();
    for line in value.lines().filter(|line| !line.trim().is_empty()) {
        let (public_key, values) = line
            .split_once('\t')
            .ok_or_else(|| command_error("invalid WireGuard allowed-ips output"))?;
        validate_key(public_key).map_err(|_| command_error("invalid WireGuard peer key"))?;
        if values.trim().is_empty() || values.trim() == "(none)" {
            return Err(command_error("WireGuard peer has no allowed IPs"));
        }
        for value in values.split_whitespace() {
            let network = value
                .parse::<ipnet::IpNet>()
                .map_err(|_| command_error("invalid WireGuard allowed IP"))?
                .trunc()
                .to_string();
            if !routes.insert(network.clone()) {
                return Err(command_error("duplicate WireGuard allowed IP"));
            }
            parsed.push(network);
        }
    }
    Ok(parsed)
}

fn parse_peer_public_keys(value: &str) -> ExecResult<Vec<String>> {
    let mut keys = HashSet::new();
    value
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let key = line.trim();
            validate_key(key).map_err(|_| command_error("invalid WireGuard peer key"))?;
            if !keys.insert(key) {
                return Err(command_error("duplicate WireGuard peer key"));
            }
            Ok(key.to_owned())
        })
        .collect()
}

fn command_error(message: &str) -> crate::exec::ExecError {
    crate::exec::ExecError::CommandFailed {
        code: None,
        stderr: message.into(),
    }
}

#[cfg(test)]
#[path = "interface_test.rs"]
mod tests;
