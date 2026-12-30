//! Devices whose Conversation Awareness the daemon temporarily switched off.

use std::fmt;

use pods_proto::addr::BdAddr;
use serde_json::{Value, json};

use crate::stored_address::{parse_device, render_device};

const VERSION: u64 = 1;
pub const KNOWN_MAX: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaRestore {
    devices: Vec<BdAddr>,
}

impl CaRestore {
    #[must_use]
    pub fn contains(&self, device: BdAddr) -> bool {
        self.devices.contains(&device)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    pub fn devices(&self) -> impl Iterator<Item = BdAddr> + '_ {
        self.devices.iter().copied()
    }

    pub fn insert(&mut self, device: BdAddr) {
        if self.contains(device) {
            return;
        }
        if self.devices.len() == KNOWN_MAX {
            self.devices.remove(0);
        }
        self.devices.push(device);
    }

    pub fn remove(&mut self, device: BdAddr) {
        self.devices.retain(|kept| *kept != device);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    Object,
    Version,
    Devices,
    Address,
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Object => "expected a JSON object",
            Self::Version => "unknown or missing version",
            Self::Devices => "expected an array of at most eight devices",
            Self::Address => "invalid device address",
        })
    }
}

/// Sample input: `{"version":1,"devices":["0a1b2c3d4e5f"]}`.
pub fn parse(text: &str) -> Result<CaRestore, ParseError> {
    let document: Value = serde_json::from_str(text).map_err(|_syntax| ParseError::Object)?;
    let object = document.as_object().ok_or(ParseError::Object)?;
    if object.get("version").and_then(Value::as_u64) != Some(VERSION) {
        return Err(ParseError::Version);
    }
    let devices = object
        .get("devices")
        .and_then(Value::as_array)
        .filter(|devices| devices.len() <= KNOWN_MAX)
        .ok_or(ParseError::Devices)?;
    let mut restore = CaRestore::default();
    for address in devices {
        let device = address
            .as_str()
            .and_then(parse_device)
            .ok_or(ParseError::Address)?;
        restore.insert(device);
    }
    Ok(restore)
}

#[must_use]
pub fn render(restore: &CaRestore) -> String {
    let devices: Vec<_> = restore.devices.iter().copied().map(render_device).collect();
    let encoded = json!(devices);
    format!("{{\"version\":{VERSION},\"devices\":{encoded}}}\n")
}

#[cfg(test)]
mod tests;
