//! The write-before-wire and clear-after-wire ordering for temporary CA.

use pods_core::ca_restore::CaRestore;
use pods_core::command::{Command, CommandError};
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

    /// The device whose restore this command cancelled, if one was owed.
    pub(super) fn prepare_ca_command(
        &mut self,
        command: Command,
    ) -> Result<Option<BdAddr>, CommandError> {
        if matches!(command, Command::SetConversationalAwareness(_))
            && let Some(device) = self.machine.connected_device()
            && self.hub.state().capabilities().conversational_awareness
        {
            let cancelled = self.cancel_ca_durably(device).map_err(|error| {
                log(&error);
                CommandError::CaRestore
            })?;
            return Ok(cancelled.then_some(device));
        }
        Ok(None)
    }

    /// A write that never left changed nothing on the pods, so the cancelled restore is owed again.
    pub(super) fn reclaim_unsent_ca(&mut self, device: BdAddr) {
        if matches!(self.fed_back.front(), Some(Input::SendFailed)) {
            let mut owed = self.policy.ca_restore_devices().clone();
            owed.insert(device);
            self.policy.set_ca_restore_devices(owed);
            self.persist_ca();
        }
    }

    fn cancel_ca_durably(&mut self, device: BdAddr) -> Result<bool, String> {
        let mut owed = self.policy.ca_restore_devices().clone();
        let mut cancelled = owed.contains(device);
        // A failed directory sync can leave the old record replayable after its removal.
        if cancelled || self.ca_save_retry.is_some() {
            owed.remove(device);
            self.save_ca(&owed)?;
            self.ca_save_retry = None;
            self.policy.set_ca_restore_devices(owed);
        } else if let Some(path) = self.ca_restore_path.as_deref() {
            let mut saved = ca_restore_file::read(path)?;
            cancelled = saved.contains(device);
            if !cancelled && !self.ca_clear_needs_sync {
                return Ok(false);
            }
            saved.remove(device);
            self.ca_clear_needs_sync = true;
            self.save_ca(&saved)?;
        } else {
            return Ok(false);
        }
        drop(self.policy.forget_ca_restore(device));
        self.machine.set_ca_suspended(false);
        Ok(cancelled)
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
            self.persist_ca();
        }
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
        let owed = self.policy.ca_restore_devices().clone();
        self.ca_save_retry = match self.save_ca(&owed) {
            Ok(()) => None,
            Err(error) => {
                log(&error);
                Some(self.started.elapsed().saturating_add(RETRY_PAUSE))
            }
        };
    }

    fn save_ca(&mut self, owed: &CaRestore) -> Result<(), String> {
        let path = self
            .ca_restore_path
            .as_deref()
            .ok_or_else(|| "ca restore: state file path unavailable".to_owned())?;
        ca_restore_file::save(path, owed)?;
        self.ca_clear_needs_sync = false;
        Ok(())
    }
}

fn ca_write(enabled: bool) -> Vec<u8> {
    ControlCommand::switch(ControlId::CONVERSATIONAL_AWARENESS, enabled).encode()
}
