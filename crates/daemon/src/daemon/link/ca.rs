//! The write-before-wire and clear-after-wire ordering for temporary CA.

use pods_core::ca_restore::CaRestore;
use pods_core::policy::{CaRequest, Effect};
use pods_core::state::State;
use pods_proto::addr::BdAddr;
use pods_proto::control::{ControlCommand, ControlId};

use super::super::{ca_restore_file, log, prefs::RETRY_PAUSE};
use super::{Driver, Input};

impl Driver {
    pub(super) fn show_owed_ca(&mut self, next: &mut State, device: BdAddr) {
        if self.policy.ca_restore_devices().contains(device) {
            next.conversational_awareness = true;
            self.machine.set_ca_suspended(true);
        }
    }

    /// The connected state never publishes the temporary off value from a reconnect report.
    pub(super) fn ca_before_publish(&mut self, next: &mut State, effects: &mut Vec<Effect>) {
        effects.retain(|effect| {
            let Effect::ConversationalAwareness(request) = *effect else {
                return true;
            };
            match request {
                CaRequest::RestoreOnReconnect(device) => {
                    self.restore_ca(device);
                }
                CaRequest::Clear(device) => {
                    if self.machine.connected_device() == Some(device)
                        && !next.capabilities().conversational_awareness
                    {
                        next.conversational_awareness = false;
                    }
                    self.clear_ca(device);
                }
                CaRequest::Suspend(_) | CaRequest::Restore(_) => return true,
            }
            false
        });
    }

    pub(super) fn route_ca(&mut self, request: CaRequest) {
        match request {
            CaRequest::Suspend(device) => self.suspend_ca(device),
            CaRequest::Restore(device) | CaRequest::RestoreOnReconnect(device) => {
                self.restore_ca(device);
            }
            CaRequest::Clear(device) => self.clear_ca(device),
        }
    }

    fn suspend_ca(&mut self, device: BdAddr) {
        if self.machine.connected_device() != Some(device) {
            return;
        }
        let mut owed = self.policy.ca_restore_devices().clone();
        owed.insert(device);
        if let Err(error) = self.save_ca(&owed) {
            log(&error);
            self.fed_back.push_back(Input::CaSuspendFailed);
            return;
        }
        self.ca_save_retry = None;
        self.policy.set_ca_restore_devices(owed);
        self.machine.set_ca_suspended(true);
        if self.try_send(&ca_write(false)) {
            self.policy
                .dictation_ca_suspend_sent(self.started.elapsed());
        }
    }

    fn restore_ca(&mut self, device: BdAddr) {
        if self.machine.connected_device() == Some(device) && self.try_send(&ca_write(true)) {
            self.machine.hold_restored_ca(self.started.elapsed());
            self.clear_ca(device);
        }
    }

    fn clear_ca(&mut self, device: BdAddr) {
        if self.machine.connected_device() == Some(device) {
            self.machine.set_ca_suspended(false);
        }
        let mut owed = self.policy.ca_restore_devices().clone();
        if owed.contains(device) {
            owed.remove(device);
            self.policy.set_ca_restore_devices(owed);
            self.persist_ca_clear();
        }
    }

    pub(super) fn retry_ca_save(&mut self) {
        if self
            .ca_save_retry
            .is_some_and(|at| self.started.elapsed() >= at)
        {
            self.persist_ca_clear();
        }
    }

    fn persist_ca_clear(&mut self) {
        self.ca_save_retry = match self.save_ca(self.policy.ca_restore_devices()) {
            Ok(()) => None,
            Err(error) => {
                log(&error);
                Some(self.started.elapsed().saturating_add(RETRY_PAUSE))
            }
        };
    }

    fn save_ca(&self, owed: &CaRestore) -> Result<(), String> {
        let path = self
            .ca_restore_path
            .as_deref()
            .ok_or_else(|| "ca restore: state file path unavailable".to_owned())?;
        ca_restore_file::save(path, owed)
    }
}

fn ca_write(enabled: bool) -> Vec<u8> {
    ControlCommand::switch(ControlId::CONVERSATIONAL_AWARENESS, enabled).encode()
}
