//! The write-before-wire and clear-after-wire ordering for temporary CA.

use std::path::Path;

use pods_core::ca_restore::CaRestore;
use pods_core::command::{Command, CommandError};
use pods_core::policy::{CaRequest, Effect};
use pods_core::state::State;
use pods_proto::addr::BdAddr;
use pods_proto::control::{ControlCommand, ControlId};

use super::super::{ca_restore_file, log, prefs::RETRY_PAUSE};
use super::{Driver, Input};

/// What the restore record still waits for once an explicit write was tried.
#[derive(Debug, Clone, Copy)]
pub(super) enum CaDebt {
    ClearOnceSent(BdAddr),
    ReclaimIfUnsent(BdAddr),
}

impl Driver {
    /// Runs before the policy sees the link up, so a record first readable now is probed like any other.
    pub(super) fn show_owed_ca(&mut self, next: &mut State, device: BdAddr) {
        if let Err(error) = self.adopt_unread_ca() {
            log(&error);
        }
        if self.policy.ca_restore_devices().contains(device) {
            next.conversational_awareness = true;
            self.machine.set_ca_suspended(true);
        }
    }

    /// Readies the record for an explicit write: off is refused unless its restore is durably gone.
    pub(super) fn prepare_ca_command(
        &mut self,
        command: Command,
    ) -> Result<Option<CaDebt>, CommandError> {
        let Command::SetConversationalAwareness(enabled) = command else {
            return Ok(None);
        };
        let Some(device) = self.machine.connected_device() else {
            return Ok(None);
        };
        if !self.hub.state().capabilities().conversational_awareness {
            return Ok(None);
        }
        if enabled {
            // The record already asks for on, so a failure here only leaves it in place.
            if let Err(error) = self.learn_ca_debt(device) {
                log(&error);
            }
            return Ok(Some(CaDebt::ClearOnceSent(device)));
        }
        let cancelled = self.cancel_ca_durably(device).map_err(|error| {
            log(&error);
            CommandError::CaRestore
        })?;
        Ok(cancelled.then_some(CaDebt::ReclaimIfUnsent(device)))
    }

    /// Settles the record right after the write was tried, while its failure is still first in line.
    pub(super) fn settle_ca_command(&mut self, debt: CaDebt) {
        let unsent = matches!(self.fed_back.front(), Some(Input::SendFailed));
        match debt {
            CaDebt::ClearOnceSent(device) if !unsent => self.forget_ca(device),
            CaDebt::ReclaimIfUnsent(device) if unsent => {
                let mut owed = self.policy.ca_restore_devices().clone();
                owed.insert(device);
                self.policy.set_ca_restore_devices(owed);
                self.persist_ca();
            }
            CaDebt::ClearOnceSent(_) | CaDebt::ReclaimIfUnsent(_) => {}
        }
    }

    pub(super) fn forget_ca(&mut self, device: BdAddr) {
        drop(self.policy.forget_ca_restore(device));
        self.clear_ca(device);
    }

    /// Whether a restore was owed; an error leaves it owed in memory and to be saved again.
    fn cancel_ca_durably(&mut self, device: BdAddr) -> Result<bool, String> {
        self.learn_ca_debt(device)?;
        let mut owed = self.policy.ca_restore_devices().clone();
        let cancelled = owed.contains(device);
        // A save still pending may be the one that takes this device off the disk.
        if !cancelled && self.ca_save_retry.is_none() {
            return Ok(false);
        }
        owed.remove(device);
        if let Err(error) = self.save_ca(&owed) {
            // A failed sync can follow the removal, so the record goes back for a restart to find.
            self.persist_ca();
            return Err(error);
        }
        self.ca_save_retry = None;
        self.policy.set_ca_restore_devices(owed);
        drop(self.policy.forget_ca_restore(device));
        self.machine.set_ca_suspended(false);
        Ok(cancelled)
    }

    /// Reads the disk unless memory already answers for `device`.
    fn learn_ca_debt(&mut self, device: BdAddr) -> Result<(), String> {
        let answered = self.policy.ca_restore_devices().contains(device)
            || self.ca_save_retry.is_some()
            || self.ca_restore_path.is_none();
        if answered && self.ca_unread.is_none() {
            return Ok(());
        }
        self.adopt_ca_disk()
    }

    /// Startup's unread record is read before anything may replace it.
    fn adopt_unread_ca(&mut self) -> Result<(), String> {
        if self.ca_unread.is_none() {
            return Ok(());
        }
        self.adopt_ca_disk()
    }

    /// Adds every device the disk owes to the policy, less those cleared while it was unread.
    fn adopt_ca_disk(&mut self) -> Result<(), String> {
        let mut owed = ca_restore_file::read(self.ca_path()?)?;
        for cleared in self.ca_unread.iter().flat_map(CaRestore::devices) {
            owed.remove(cleared);
        }
        for device in self.policy.ca_restore_devices().devices() {
            owed.insert(device);
        }
        self.policy.set_ca_restore_devices(owed);
        self.ca_unread = None;
        Ok(())
    }

    /// The connected state never publishes the temporary off value from a reconnect report.
    pub(super) fn ca_before_publish(&mut self, effects: &mut Vec<Effect>) {
        effects.retain(|effect| {
            let Effect::ConversationalAwareness(request) = *effect else {
                return true;
            };
            match request {
                CaRequest::RestoreOnReconnect(device) => {
                    self.restore_ca(device);
                }
                CaRequest::Clear(device) => self.clear_ca(device),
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
        if let Err(error) = self.save_suspended_ca(device) {
            log(&error);
            self.fed_back.push_back(Input::CaSuspendFailed);
            return;
        }
        self.machine.set_ca_suspended(true);
        if self.try_send(&ca_write(false)) {
            self.policy
                .dictation_ca_suspend_sent(self.started.elapsed());
        }
    }

    fn save_suspended_ca(&mut self, device: BdAddr) -> Result<(), String> {
        self.adopt_unread_ca()?;
        let mut owed = self.policy.ca_restore_devices().clone();
        owed.insert(device);
        self.save_ca(&owed)?;
        self.ca_save_retry = None;
        self.policy.set_ca_restore_devices(owed);
        Ok(())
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
        if let Some(cleared) = &mut self.ca_unread {
            cleared.insert(device);
        } else if !owed.contains(device) {
            return;
        }
        owed.remove(device);
        self.policy.set_ca_restore_devices(owed);
        self.persist_ca();
    }

    pub(super) fn retry_ca_save(&mut self) {
        if self
            .ca_save_retry
            .is_some_and(|at| self.started.elapsed() >= at)
        {
            self.persist_ca();
        }
    }

    fn persist_ca(&mut self) {
        self.ca_save_retry = match self.save_owed_ca() {
            Ok(()) => None,
            Err(error) => {
                log(&error);
                Some(self.started.elapsed().saturating_add(RETRY_PAUSE))
            }
        };
    }

    fn save_owed_ca(&mut self) -> Result<(), String> {
        self.adopt_unread_ca()?;
        self.save_ca(self.policy.ca_restore_devices())
    }

    fn save_ca(&self, owed: &CaRestore) -> Result<(), String> {
        ca_restore_file::save(self.ca_path()?, owed)
    }

    fn ca_path(&self) -> Result<&Path, String> {
        self.ca_restore_path
            .as_deref()
            .ok_or_else(|| "ca restore: state file path unavailable".to_owned())
    }
}

fn ca_write(enabled: bool) -> Vec<u8> {
    ControlCommand::switch(ControlId::CONVERSATIONAL_AWARENESS, enabled).encode()
}
