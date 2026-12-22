//! Whether a drop while worn is recovered or held, from the reason BlueZ 5.83+ gives with it.

use std::time::Duration;

use pods_core::command::Command;
use pods_core::link::Event;
use pods_proto::addr::BdAddr;

use super::Driver;

/// Window pairing BlueZ 5.83+ `Device1.Disconnected` with its adjacent `PropertiesChanged(Connected=false)`.
pub(super) const DISCONNECT_REASON_WINDOW_MS: u64 = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::daemon) enum DisconnectReason {
    /// Remote, timeout, or unspecified drop from BlueZ 5.83+ `Device1.Disconnected`.
    Drop,
    /// Local host disconnect, authentication failure, or unrecognized reason.
    Hold,
}

impl Driver {
    pub(super) fn take_disconnect_reason(&mut self, device: BdAddr, reason: DisconnectReason) {
        let now = self.started.elapsed();
        let window = Duration::from_millis(DISCONNECT_REASON_WINDOW_MS);
        self.disconnect_reason = Some((device, reason, now));
        if let Some((held_device, at)) = self.unrequested_hold
            && held_device == device
            && now.saturating_sub(at) <= window
        {
            self.unrequested_hold = None;
            if reason == DisconnectReason::Drop && self.policy.manual_disconnect_held() {
                self.policy.worn_drop(device, now);
            }
        }
    }

    pub(super) fn apply_disconnect_policy(
        &mut self,
        event: Event<'_>,
        external_disconnect: bool,
        now: Duration,
    ) {
        if let Event::DeviceUp(device) = event {
            if self.disconnect_reason.is_some_and(|(d, _, _)| d == device) {
                self.disconnect_reason = None;
            }
            if self.unrequested_hold.is_some_and(|(d, _)| d == device) {
                self.unrequested_hold = None;
            }
        } else if let Event::DeviceGone(device) = event {
            if self.disconnect_reason.is_some_and(|(d, _, _)| d == device) {
                self.disconnect_reason = None;
            }
            if self.unrequested_hold.is_some_and(|(d, _)| d == device) {
                self.unrequested_hold = None;
            }
            self.policy.cancel_recovery_for(device);
        } else if matches!(event, Event::BluezLost) {
            self.disconnect_reason = None;
            self.unrequested_hold = None;
            self.policy.cancel_recovery();
        }
        // Refused or not: a disconnect asked for after a drop must still stop the reconnect.
        if matches!(
            event,
            Event::Command {
                command: Command::Disconnect,
                ..
            }
        ) {
            self.unrequested_hold = None;
            self.policy.manual_disconnect();
            return;
        }
        if let Event::DeviceDown(device) = event
            && external_disconnect
        {
            let window = Duration::from_millis(DISCONNECT_REASON_WINDOW_MS);
            let reason = self
                .disconnect_reason
                .take_if(|(d, _, at)| *d == device && now.saturating_sub(*at) <= window)
                .map(|(_, reason, _)| reason);
            match reason {
                Some(DisconnectReason::Drop) => {
                    self.unrequested_hold = None;
                    self.policy.worn_drop(device, now);
                }
                Some(DisconnectReason::Hold) => {
                    self.unrequested_hold = None;
                    self.policy.manual_disconnect();
                }
                None => {
                    self.unrequested_hold = Some((device, now));
                    self.policy.manual_disconnect();
                }
            }
        }
    }
}
