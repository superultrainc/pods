//! The kept case on the driver: kept from each reading, forgotten once ruled out, shown on a blank case.

use std::time::Duration;

use pods_core::case_memory;
use pods_core::policy::Sighting;
use pods_core::state::State;
use pods_proto::addr::BdAddr;

use super::Driver;

impl Driver {
    /// Shows a fresh kept reading of `device` on a blank case; true when it did.
    pub(super) fn restore_case(&self, next: &mut State, device: Option<BdAddr>, now: u64) -> bool {
        self.outlets
            .case
            .borrow()
            .is_some_and(|kept| kept.restore(next, device, now))
    }

    /// A recent case advert supersedes the older case reading relayed by a connected bud.
    pub(super) fn prefer_case_advert(&mut self, next: &mut State, now: Duration) {
        if next.connected
            && let Some(device) = self.machine.active_device()
            && let Some(charge) = self.policy.recent_case_charge(device, now)
        {
            next.batteries.case = Some(charge);
            let _ = self.machine.take_case_reading();
        }
    }

    /// Keeps each case percent the pods send, forgets one a nibble rules out, and fills a blank case from a fresh one.
    pub(super) fn keep_case(&mut self, next: &mut State) {
        let device = self.machine.active_device().or(next.advert_device);
        let now = (self.unix_now)();
        let reading = self
            .machine
            .take_case_reading()
            .or(self.policy.take_case_reading());
        if let Some(reading) = reading {
            self.outlets.case.send_if_modified(|kept| {
                let remembered = case_memory::remember(kept.as_ref(), reading, device, now);
                let changed = remembered.is_some();
                if changed {
                    *kept = remembered;
                }
                changed
            });
        }
        self.outlets.case.send_if_modified(|kept| {
            let ruled_out = kept.is_some_and(|kept| kept.ruled_out_by(next.batteries.case, device));
            if ruled_out {
                *kept = None;
            }
            ruled_out
        });
        // A link that came up while the buds are worn reads no case.
        self.restore_case(next, device, now);
    }

    /// Reads an advert over the kept case, so the blank case after a restart does not take the coarse nibble instead.
    pub(super) fn advert(
        &mut self,
        next: &mut State,
        sighting: &Sighting,
        now: Duration,
    ) -> Option<BdAddr> {
        let active = self.machine.active_device();
        let ours = active.or(next.advert_device).or(self.policy.keyed_device());
        let filled = self.restore_case(next, ours, (self.unix_now)());
        let connect = self.policy.advert(next, sighting, active, now);
        // An advert that did not resolve to the kept device leaves the case blank, as it found it.
        if filled && active.or(next.advert_device) != ours {
            next.batteries.case = None;
        }
        connect
    }
}
