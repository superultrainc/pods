//! The last case reading kept across restarts, so a link that comes up while the buds are worn does not blank the case.

use std::fmt;

use pods_proto::addr::BdAddr;
use pods_proto::battery::Charge;
use serde_json::{Value, json};

use crate::state::State;

pub const VERSION: u32 = 1;

/// A closed case holds its charge for hours, but a case on a cable climbs, so an hour bounds how stale a restored reading can be.
pub const TTL_SECS: u64 = 3_600;

/// A steady reading is dated again this often, so its age runs at most ten minutes past its last sighting and the file is written no more often.
pub const RENEW_SECS: u64 = 600;

const VERSION_KEY: &str = "version";
const DEVICE_KEY: &str = "device";
const LEVEL_KEY: &str = "level";
const CHARGING_KEY: &str = "charging";
const SEEN_KEY: &str = "seen";

/// The clear nibble counts tenths, so it tells a percent only to its ten.
const PERCENT_PER_TEN: u8 = 10;

const OCTETS: usize = 6;
const HEX_RADIX: u32 = 16;
const MAX_LEVEL: u64 = 100;

/// One case reading, the device it came from, and the Unix second it was last dated, at most `RENEW_SECS` before its last sighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaseMemory {
    pub device: BdAddr,
    pub charge: Charge,
    pub seen: u64,
}

impl CaseMemory {
    /// Fills a blank case from a fresh memory of the same device; true when it filled.
    pub fn restore(&self, state: &mut State, device: Option<BdAddr>, now: u64) -> bool {
        if state.batteries.case.is_some() || device != Some(self.device) || !self.fresh(now) {
            return false;
        }
        state.batteries.case = Some(self.charge);
        true
    }

    /// Whether `now` is within `TTL_SECS` after `seen`; a clock behind `seen` is not.
    #[must_use]
    pub fn fresh(&self, now: u64) -> bool {
        self.age(now).is_some_and(|age| age <= TTL_SECS)
    }

    fn age(&self, now: u64) -> Option<u64> {
        now.checked_sub(self.seen)
    }

    /// Whether `shown`, the case on show for `device`, lies in another ten, as a nibble that rules this record out leaves it.
    #[must_use]
    pub fn ruled_out_by(&self, shown: Option<Charge>, device: Option<BdAddr>) -> bool {
        device == Some(self.device)
            && shown.is_some_and(|shown| !same_ten(shown.level, self.charge.level))
    }
}

/// Whether two percents share a ten, the most the clear nibble can tell apart.
#[must_use]
pub const fn same_ten(one: u8, other: u8) -> bool {
    one / PERCENT_PER_TEN == other / PERCENT_PER_TEN
}

/// The memory a reading the pods sent makes; `None` while the kept one holds the same reading and is under `RENEW_SECS` old.
#[must_use]
pub fn remember(
    kept: Option<&CaseMemory>,
    reading: Charge,
    device: Option<BdAddr>,
    now: u64,
) -> Option<CaseMemory> {
    let device = device?;
    let current = kept.is_some_and(|kept| {
        kept.device == device
            && kept.charge == reading
            && kept.age(now).is_some_and(|age| age < RENEW_SECS)
    });
    (!current).then_some(CaseMemory {
        device,
        charge: reading,
        seen: now,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMemoryError {
    NotAnObject,
    Version,
    Device,
    Level,
    Charging,
    Seen,
}

impl fmt::Display for CaseMemoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotAnObject => "not a JSON object",
            Self::Version => "no version 1",
            Self::Device => "no device of 12 hex digits",
            Self::Level => "no level from 0 to 100",
            Self::Charging => "no charging switch",
            Self::Seen => "no seen second",
        })
    }
}

// Sample input: `{"version":1,"device":"0a1b2c3d4e5f","level":83,"charging":false,"seen":1795000000}`.
pub fn parse(text: &str) -> Result<CaseMemory, CaseMemoryError> {
    let document: Option<Value> = serde_json::from_str(text).ok();
    let object = document
        .as_ref()
        .and_then(Value::as_object)
        .ok_or(CaseMemoryError::NotAnObject)?;
    if object.get(VERSION_KEY).and_then(Value::as_u64) != Some(u64::from(VERSION)) {
        return Err(CaseMemoryError::Version);
    }
    let device = object
        .get(DEVICE_KEY)
        .and_then(Value::as_str)
        .and_then(device_of)
        .ok_or(CaseMemoryError::Device)?;
    let level = object
        .get(LEVEL_KEY)
        .and_then(Value::as_u64)
        .filter(|level| *level <= MAX_LEVEL)
        .and_then(|level| u8::try_from(level).ok())
        .ok_or(CaseMemoryError::Level)?;
    let charging = object
        .get(CHARGING_KEY)
        .and_then(Value::as_bool)
        .ok_or(CaseMemoryError::Charging)?;
    let seen = object
        .get(SEEN_KEY)
        .and_then(Value::as_u64)
        .ok_or(CaseMemoryError::Seen)?;
    Ok(CaseMemory {
        device,
        charge: Charge { level, charging },
        seen,
    })
}

/// One line of JSON with its newline.
#[must_use]
pub fn render(memory: &CaseMemory) -> String {
    let mut device = String::new();
    for octet in memory.device.octets().map(u32::from) {
        device.extend(char::from_digit(octet / HEX_RADIX, HEX_RADIX));
        device.extend(char::from_digit(octet % HEX_RADIX, HEX_RADIX));
    }
    let document = json!({
        VERSION_KEY: VERSION,
        DEVICE_KEY: device,
        LEVEL_KEY: memory.charge.level,
        CHARGING_KEY: memory.charge.charging,
        SEEN_KEY: memory.seen,
    });
    format!("{document}\n")
}

// Sample input: `0a1b2c3d4e5f`, exactly two hex digits per octet and no separators.
fn device_of(text: &str) -> Option<BdAddr> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if pairs.len() != OCTETS || !rest.is_empty() {
        return None;
    }
    let mut octets = [0_u8; OCTETS];
    for (octet, &[high, low]) in octets.iter_mut().zip(pairs) {
        let high = char::from(high).to_digit(HEX_RADIX)?;
        let low = char::from(low).to_digit(HEX_RADIX)?;
        *octet = u8::try_from(high.checked_mul(HEX_RADIX)?.checked_add(low)?).ok()?;
    }
    Some(BdAddr::from(octets))
}

#[cfg(test)]
mod tests;
