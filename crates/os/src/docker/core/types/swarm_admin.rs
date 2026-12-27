//! Values for cluster-wide Swarm administration, checked before they reach a command.

use std::fmt;

use ipnet::Ipv4Net;
use zeroize::Zeroize;

use crate::docker::handles::swarm::SwarmInitBuilder;

const UNLOCK_KEY_PREFIX: &str = "SWMKEY-1-";

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SwarmValueError {
    #[error("That is not a Swarm unlock key; it starts with {UNLOCK_KEY_PREFIX}.")]
    UnlockKey,
    #[error("Node certificates must be valid for at least one hour.")]
    CertExpiry,
    #[error("An address pool needs at least one subnet.")]
    EmptyPool,
    #[error("The subnet mask length must be between 8 and 29.")]
    MaskLength,
    #[error("{subnet} cannot be split into /{mask_length} subnets.")]
    Unsplittable { subnet: Ipv4Net, mask_length: u8 },
    #[error("{0} has host bits set.")]
    HostBits(Ipv4Net),
    #[error("{0} overlaps {1}.")]
    Overlap(Ipv4Net, Ipv4Net),
}

/// The key that unlocks an autolocked manager after a restart. Never printed by `Debug`, and wiped
/// from memory when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct UnlockKey(String);

impl UnlockKey {
    pub fn parse(value: &str) -> Result<Self, SwarmValueError> {
        let value = value.trim();
        let valid = value.strip_prefix(UNLOCK_KEY_PREFIX).is_some_and(|rest| {
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || "+/=-".contains(c))
        });
        valid.then(|| Self(value.to_string())).ok_or(SwarmValueError::UnlockKey)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for UnlockKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnlockKey(..)")
    }
}

impl Drop for UnlockKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// How long a node certificate stays valid. Docker refuses less than an hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CertExpiry {
    hours: u32,
}

impl CertExpiry {
    pub fn hours(hours: u32) -> Result<Self, SwarmValueError> {
        if hours == 0 {
            return Err(SwarmValueError::CertExpiry);
        }
        Ok(Self { hours })
    }

    /// The Go duration `--cert-expiry` takes.
    pub fn flag_value(self) -> String {
        format!("{}h", self.hours)
    }
}

/// The ranges Swarm carves overlay subnets from. It can only be chosen when the cluster is created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressPool {
    subnets: Vec<Ipv4Net>,
    mask_length: u8,
}

impl AddressPool {
    pub fn new(subnets: Vec<Ipv4Net>, mask_length: u8) -> Result<Self, SwarmValueError> {
        if subnets.is_empty() {
            return Err(SwarmValueError::EmptyPool);
        }
        if !(8..=29).contains(&mask_length) {
            return Err(SwarmValueError::MaskLength);
        }
        for (index, subnet) in subnets.iter().enumerate() {
            if subnet.prefix_len() == 0 || subnet.prefix_len() > mask_length {
                return Err(SwarmValueError::Unsplittable {
                    subnet: *subnet,
                    mask_length,
                });
            }
            if *subnet != subnet.trunc() {
                return Err(SwarmValueError::HostBits(*subnet));
            }
            let overlaps = |other: &&Ipv4Net| other.contains(subnet) || subnet.contains(*other);
            if let Some(other) = subnets[..index].iter().find(overlaps) {
                return Err(SwarmValueError::Overlap(*subnet, *other));
            }
        }
        Ok(Self { subnets, mask_length })
    }

    pub fn apply<'a>(&self, mut init: SwarmInitBuilder<'a>) -> SwarmInitBuilder<'a> {
        for subnet in &self.subnets {
            init = init.default_addr_pool(subnet.to_string());
        }
        init.default_addr_pool_mask_length(self.mask_length)
    }
}
