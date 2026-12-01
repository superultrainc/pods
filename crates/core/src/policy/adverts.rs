//! BLE case readings with or without a link, and bud readings and wear edges while the link is down.

use std::time::Duration;

use pods_proto::addr::BdAddr;
use pods_proto::battery::{BatteryReport, Charge};
use pods_proto::keys::ProximityKeys;
use pods_proto::model::{Product, product};
use pods_proto::proximity::{self, ADVERT_LEN, AdvertData, ConnectionState, Lid};

use super::Effect;
use crate::case_memory;
use crate::link::{SavedKeys, Signal};
use crate::state::{AdvertIntake, LidState, State};

const CONNECT_COOLDOWN_MS: u64 = 30_000;
const MANUAL_HOLD_CLEAR_MS: u64 = 10_000;
/// The case advertises about every two seconds; allow missed adverts.
const CASE_ADVERT_FRESH_MS: u64 = 10_000;

/// The log line of a wear edge that dials nothing, followed by its reason: `link: worn, no connect: cooldown`.
pub const WORN_NO_CONNECT_LINE: &str = "link: worn, no connect";

/// An advert as BlueZ reported it: where it came from, and the bytes after Apple's company identifier, the pods' or the case's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sighting {
    pub address: BdAddr,
    pub data: AdvertData,
}

/// What BlueZ made of the monitor's registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorFact {
    Registered,
    /// Observation stopped while the monitor registers again.
    Interrupted,
    /// No adapter offers advert monitors, or each registration was refused.
    Unavailable,
}

impl MonitorFact {
    pub(super) const fn intake(self) -> AdvertIntake {
        match self {
            Self::Registered => AdvertIntake::Listening,
            Self::Interrupted => AdvertIntake::Paused,
            Self::Unavailable => AdvertIntake::Unavailable,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Adverts {
    keys: Option<SavedKeys>,
    /// From `Signal::Up` to `Signal::Down`, so a channel retry with the device still connected reads adverts.
    link_up: bool,
    was_worn: Option<bool>,
    last_connect: Option<Duration>,
    manual_hold: bool,
    out_since: Option<Duration>,
    /// The case percent the last advert decrypted, until the driver takes it.
    case_reading: Option<Charge>,
    /// Why the last wear edge dialed nothing, until the policy logs it.
    skipped: Option<&'static str>,
    case_seen: Option<(Duration, Charge)>,
}

impl Adverts {
    pub(super) fn new(keys: Option<SavedKeys>) -> Self {
        Self {
            keys,
            ..Self::default()
        }
    }

    /// The device the saved keys were bound to, when they record one.
    pub(super) fn device(&self) -> Option<BdAddr> {
        self.keys.as_ref().and_then(|saved| saved.device)
    }

    pub(super) const fn take_case_reading(&mut self) -> Option<Charge> {
        self.case_reading.take()
    }

    pub(super) const fn wanted(&self) -> bool {
        self.keys.is_some()
    }

    pub(super) fn recent_case_charge(&self, device: BdAddr, now: Duration) -> Option<Charge> {
        if self.device() == Some(device) {
            self.recent_case(now)
        } else {
            None
        }
    }

    fn recent_case(&self, now: Duration) -> Option<Charge> {
        self.case_seen
            .filter(|(at, _)| now.saturating_sub(*at) < Duration::from_millis(CASE_ADVERT_FRESH_MS))
            .map(|(_, charge)| charge)
    }

    pub(super) fn read(
        &mut self,
        state: &mut State,
        sighting: &Sighting,
        active_device: Option<BdAddr>,
        now: Duration,
    ) -> Option<BdAddr> {
        let saved = self.keys.as_ref()?;
        // Legacy keys without an address can supply readings only while no device holds the link.
        if active_device.is_some_and(|device| saved.device != Some(device)) {
            return None;
        }
        let (in_case, connection, case_reading) = match &sighting.data {
            AdvertData::Case(sealed) => {
                let block =
                    proximity::read_case(&proximity::open(sealed, &saved.keys.payload)).ok()?;
                state.batteries.case = Some(block.case);
                // While the link is up, only it updates the buds.
                if !self.link_up {
                    state.batteries.left = block.left.or(state.batteries.left);
                    state.batteries.right = block.right.or(state.batteries.right);
                }
                state.lid_state = lid_state(block.lid);
                self.case_reading = Some(block.case);
                self.case_seen = Some((now, block.case));
                state.advert_device = saved.device;
                return None;
            }
            AdvertData::Pods(data) if !self.link_up => read(
                state,
                &saved.keys,
                sighting.address,
                data,
                self.recent_case(now),
            )?,
            AdvertData::Pods(_) => return None,
        };
        self.case_reading = case_reading;
        state.advert_device = saved.device;
        if state.connected || state.advert_intake != AdvertIntake::Listening {
            return None;
        }
        let device = saved.device?;
        let worn = state.ear.any_in_ear();
        let edge = self.was_worn.replace(worn) == Some(false) && worn;
        self.clear_hold(worn, in_case, now);
        let cooled = self.last_connect.is_none_or(|last| {
            now.saturating_sub(last) >= Duration::from_millis(CONNECT_COOLDOWN_MS)
        });
        let skipped = if connection != ConnectionState::Disconnected {
            Some("the advert does not report disconnection")
        } else if self.manual_hold {
            Some("held after a disconnect")
        } else if !cooled {
            Some("cooldown")
        } else {
            None
        };
        if edge {
            self.skipped = skipped;
        }
        (edge && skipped.is_none()).then_some(device)
    }

    /// Why the last wear edge dialed nothing, once.
    pub(super) const fn take_skipped(&mut self) -> Option<&'static str> {
        self.skipped.take()
    }

    pub(super) fn connect_attempted(&mut self, now: Duration) {
        self.last_connect = Some(now);
    }

    pub(super) fn manual_disconnect(&mut self) {
        self.manual_hold = true;
        self.interrupt_wear_observation();
    }

    pub(super) const fn manual_disconnect_held(&self) -> bool {
        self.manual_hold
    }

    pub(super) fn interrupt_wear_observation(&mut self) {
        self.was_worn = None;
        self.out_since = None;
    }

    fn clear_hold(&mut self, worn: bool, in_case: bool, now: Duration) {
        if !self.manual_hold {
            return;
        }
        if !worn {
            self.out_since.get_or_insert(now);
        }
        if (!worn && in_case)
            || self.out_since.is_some_and(|since| {
                now.saturating_sub(since) >= Duration::from_millis(MANUAL_HOLD_CLEAR_MS)
            })
        {
            self.manual_hold = false;
            self.out_since = None;
        } else if worn {
            self.out_since = None;
        }
    }

    /// Starts the monitor when the first keys arrive.
    pub(super) fn follow(&mut self, signal: &Signal) -> Option<Effect> {
        let was = self.wanted();
        match signal {
            Signal::Up { .. } => {
                self.link_up = true;
                self.manual_hold = false;
                self.interrupt_wear_observation();
            }
            Signal::Down => self.link_up = false,
            Signal::Lost { .. } | Signal::Uplink(_) | Signal::Awareness(_) => {}
            Signal::Keys(keys) => {
                if self.keys.as_ref() != Some(keys) {
                    self.interrupt_wear_observation();
                    self.case_seen = None;
                }
                self.keys = Some(keys.clone());
            }
        }
        (!was && self.wanted()).then_some(Effect::Monitor)
    }
}

/// Reads the buds' status and returns their exact case charge only when no fresh case advert takes precedence.
fn read(
    state: &mut State,
    keys: &ProximityKeys,
    address: BdAddr,
    data: &[u8; ADVERT_LEN],
    direct_case: Option<Charge>,
) -> Option<(bool, ConnectionState, Option<Charge>)> {
    if !proximity::resolves(address, &keys.identity) {
        return None;
    }
    let advert = proximity::parse(data).ok()?;
    if let Product::AirPods(model) = product(advert.product) {
        state.model = model;
    }
    let headset = state.model.capabilities().is_headset;
    let opened = proximity::open(&advert.sealed, &keys.payload);
    let decrypted = BatteryReport::parse_decrypted(
        &opened,
        advert.primary_left,
        advert.this_pod_in_case,
        headset,
    );
    let mut both_charging = false;
    let mut exact_case = None;
    if let Ok(mut report) = decrypted {
        both_charging = [report.batteries.left, report.batteries.right]
            .into_iter()
            .all(|charge| charge.is_some_and(|charge| charge.charging));
        exact_case = report
            .batteries
            .case
            .take()
            .filter(|_| direct_case.is_none());
        state.batteries.apply(&report);
        state.primary = report.primary.or(state.primary);
    }
    if let Some(charge) = direct_case.or(exact_case) {
        state.batteries.case = Some(charge);
    } else if !headset && let Some(tenths) = advert.case {
        // A headset has no case, and its nibble reads 0 rather than the unknown 15.
        state.batteries.case = Some(coarse_case(state.batteries.case, tenths));
    }
    state.ear = advert.ear;
    if direct_case.is_none() {
        state.lid_state = lid_state(advert.lid);
    }
    let in_case = advert.this_pod_in_case && (advert.lid == Lid::Closed || both_charging);
    Some((in_case, advert.connection, exact_case))
}

fn lid_state(lid: Lid) -> LidState {
    match lid {
        Lid::Open => LidState::Open,
        Lid::Closed => LidState::Closed,
        Lid::Unknown => LidState::Unknown,
    }
}

/// Assumes the clear nibble is the percent's tens digit, so a held reading in the same ten keeps its level and takes only the charging flag.
fn coarse_case(held: Option<Charge>, tenths: Charge) -> Charge {
    match held {
        Some(held) if case_memory::same_ten(held.level, tenths.level) => Charge {
            charging: tenths.charging,
            ..held
        },
        Some(_) | None => tenths,
    }
}

#[cfg(test)]
mod tests;
