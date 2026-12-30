//! The write-before-wire and clear-after-wire ordering for temporary CA.

mod ledger;

use std::future::poll_fn;
use std::mem;
use std::path::PathBuf;

use pods_core::command::{Command, CommandError, Outcome};
use pods_core::link::Phase;
use pods_core::policy::{CaRequest, Effect};
use pods_core::state::State;
use pods_proto::addr::BdAddr;
use pods_proto::control::{ControlCommand, ControlId};
use tokio::sync::oneshot;

use super::super::ca_restore_file::{Answer, LoadOutcome, Writer};
use super::super::prefs::RETRY_PAUSE;
use super::{Driver, INPUT_QUEUE, Input};
pub(super) use ledger::Ledger;
use ledger::Waiting;

impl Driver {
    pub(super) fn open_ca_record(&mut self, path: PathBuf, loaded: LoadOutcome) {
        match &loaded {
            LoadOutcome::Loaded(owed) => self.policy.set_ca_restore_devices(owed.clone()),
            LoadOutcome::Unreadable => self.ca.unread = true,
        }
        self.ca.writer = Some(Writer::start(path, loaded));
    }

    /// Runs on a stopped machine, so commands are refused, nothing is sent and only the disk is brought up to date.
    pub(super) async fn close_ca_record(&mut self) {
        // A change that failed before the stop came here is due now, and that is its one more try.
        let mut retry = self.ca.deadline().is_none();
        self.ca.retry_now();
        self.advance_ca();
        while self.ca.in_flight.is_some() {
            let answer = poll_fn(|context| self.ca.poll_answer(context)).await;
            let again = answer.saved.is_err() && mem::take(&mut retry);
            self.take_ca_answer(answer);
            if again {
                self.ca.retry_now();
            }
            self.advance_ca();
        }
    }

    /// Runs after every turn, so whatever the turn left to save starts as soon as the writer is free.
    pub(super) fn advance_ca(&mut self) {
        self.refuse_unlinked_ca();
        // A failed write is told to the machine before any later command.
        while !self.unsent()
            && let Some(on) = self.ca.waiting.pop_front_if(|command| command.enabled)
        {
            self.switch_ca_on(on.device, on.reply);
        }
        let now = self.started.elapsed();
        let policy = &self.policy;
        // A suspension given up while it waited for the writer leaves the disk alone.
        self.ca
            .suspend
            .take_if(|device| !policy.ca_suspend_wanted(*device, now));
        self.ca.start_job(now);
    }

    /// A job already started for one of these commands goes on, and its end puts the debt back.
    fn refuse_unlinked_ca(&mut self) {
        let linked = self.machine.connected_device();
        let (kept, gone) = mem::take(&mut self.ca.waiting)
            .into_iter()
            .partition(|command| Some(command.device) == linked);
        self.ca.waiting = kept;
        for command in gone {
            refuse(command.reply, CommandError::NotConnected);
        }
    }

    /// Runs before the policy sees the link up, so an owed device is probed and shown on.
    pub(super) fn show_owed_ca(&mut self, next: &mut State, device: BdAddr) {
        self.ca.load |= self.ca.unread;
        if self.policy.ca_restore_devices().contains(device) {
            next.conversational_awareness = true;
            self.machine.set_ca_suspended(true);
        }
    }

    /// On is written at once and off once its record is gone; either waits behind an earlier one.
    pub(super) fn take_ca_command(&mut self, enabled: bool, reply: oneshot::Sender<Outcome>) {
        let supported = self.hub.state().capabilities().conversational_awareness;
        let recorded = supported && self.ca.writer.is_some();
        let Some(device) = self.machine.connected_device().filter(|_| recorded) else {
            self.command(Command::SetConversationalAwareness(enabled), reply);
            return;
        };
        if self.ca.waiting.len() >= INPUT_QUEUE {
            refuse(reply, CommandError::Timeout);
        } else {
            self.ca.waiting.push_back(Waiting {
                enabled,
                device,
                reply,
            });
        }
    }

    fn switch_ca_on(&mut self, device: BdAddr, reply: oneshot::Sender<Outcome>) {
        self.command(Command::SetConversationalAwareness(true), reply);
        if self.unsent() {
            // A debt only the disk has is learned now, for the next link to restore.
            self.ca.load = true;
        } else {
            self.forget_ca(device);
        }
    }

    /// Whether the write just tried failed, which is then first in line.
    fn unsent(&self) -> bool {
        matches!(self.fed_back.front(), Some(Input::SendFailed))
    }

    pub(super) fn forget_ca(&mut self, device: BdAddr) {
        drop(self.policy.forget_ca_restore(device));
        self.clear_ca(device);
    }

    /// The end of a job: what waited for it goes on only if the link, the policy and the disk still agree.
    pub(super) fn take_ca_answer(&mut self, answer: Answer) {
        let Some(job) = self.ca.in_flight.take() else {
            return;
        };
        let now = self.started.elapsed();
        let Answer { before, saved } = answer;
        let first_read = before.is_some() && mem::take(&mut self.ca.unread);
        let owed_before = |device| {
            self.policy.ca_restore_devices().contains(device)
                || before
                    .as_ref()
                    .is_some_and(|before| before.contains(device))
        };
        // A restore already wanted off the disk is not a debt this off cancelled.
        let cancelled = job
            .off
            .filter(|device| !self.ca.wanted.clears(*device) && owed_before(*device));
        let off = job
            .off
            .and_then(|device| Some((device, self.ca.take_off(device)?)));
        let mut owed = match &saved {
            Ok(owed) => {
                self.ca.wanted.settle(&job.edits);
                owed.clone()
            }
            Err(_) => before.unwrap_or_else(|| self.policy.ca_restore_devices().clone()),
        };
        if let (Ok(_), Some((device, _))) = (&saved, &off) {
            self.ca.wanted.forget(*device);
            self.ca.suspend.take_if(|suspended| suspended == device);
        } else if let Some(device) = cancelled {
            // A failed sync can follow the removal, and an off that never ran cancels nothing.
            self.ca.owe(device);
        }
        self.ca.wanted.apply(&mut owed);
        self.policy.set_ca_restore_devices(owed);
        if let Some((device, reply)) = off {
            if saved.is_ok() {
                self.switch_ca_off(device, reply, cancelled.is_some());
            } else {
                refuse(reply, CommandError::CaRestore);
                self.end_suspend(device);
            }
        }
        if let Some(device) = job.suspend {
            self.finish_suspend(device, saved.is_ok());
        }
        if first_read {
            self.adopt_ca();
        }
        let failed = saved.is_err() && !self.ca.wanted.is_empty();
        self.ca.retry = failed.then(|| now.saturating_add(RETRY_PAUSE));
        self.ca.failures.note(saved.map(|_owed| ()));
        self.release_inhibitor();
    }

    /// Only a write that left keeps the debt cancelled.
    fn switch_ca_off(&mut self, device: BdAddr, reply: oneshot::Sender<Outcome>, cancelled: bool) {
        drop(self.policy.forget_ca_restore(device));
        self.machine.set_ca_suspended(false);
        self.command(Command::SetConversationalAwareness(false), reply);
        if cancelled && self.unsent() {
            let mut owed = self.policy.ca_restore_devices().clone();
            owed.insert(device);
            self.policy.set_ca_restore_devices(owed);
            self.ca.owe(device);
        }
    }

    /// The off write follows its record only while the same link's recording still waits for it.
    fn finish_suspend(&mut self, device: BdAddr, saved: bool) {
        // A client's off that came during the save takes the suspension's place.
        let replaced = !self.ca.waiting.is_empty();
        let linked = self.machine.connected_device() == Some(device);
        let now = self.started.elapsed();
        if saved && linked && !replaced && self.policy.ca_suspend_wanted(device, now) {
            self.machine.set_ca_suspended(true);
            if self.try_send(&ca_write(false)) {
                self.policy
                    .dictation_ca_suspend_sent(self.started.elapsed());
            }
            return;
        }
        // CA was never switched off, and even a failed save may have left the record behind.
        self.clear_ca(device);
        if !replaced {
            self.end_suspend(device);
        }
    }

    /// Lets a recording that still waits for its record go on with CA left on; past its deadline the next tick does.
    fn end_suspend(&mut self, device: BdAddr) {
        self.ca.suspend.take_if(|suspended| *suspended == device);
        let now = self.started.elapsed();
        if self.policy.ca_suspend_wanted(device, now) {
            self.fed_back.push_back(Input::CaSuspendFailed);
        }
    }

    /// A record first read after its device's channel opened is shown and probed as if it had been read before.
    fn adopt_ca(&mut self) {
        let linked = matches!(
            self.machine.phase(),
            Phase::AwaitHandshakeAck { .. } | Phase::AwaitFeaturesAck { .. } | Phase::Up { .. }
        );
        let owed = self.policy.ca_restore_devices();
        if !linked
            || !self
                .machine
                .active_device()
                .is_some_and(|device| owed.contains(device))
        {
            return;
        }
        self.machine.set_ca_suspended(true);
        let mut next = self.hub.state();
        next.conversational_awareness = true;
        self.publish(next);
        if let Some(request) = self.policy.ca_restore_adopted(self.started.elapsed()) {
            self.route_ca(request);
        }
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
            CaRequest::Suspend(device) => {
                if !self.ca.request_suspend(device) {
                    self.fed_back.push_back(Input::CaSuspendFailed);
                }
            }
            CaRequest::Restore(device) | CaRequest::RestoreOnReconnect(device) => {
                self.restore_ca(device);
            }
            CaRequest::Clear(device) => self.clear_ca(device),
        }
    }

    fn restore_ca(&mut self, device: BdAddr) {
        if self.machine.connected_device() == Some(device) && self.try_send(&ca_write(true)) {
            self.machine.hold_restored_ca(self.started.elapsed());
            self.clear_ca(device);
        }
    }

    /// The policy stops owing `device` now, and the disk follows as soon as it can.
    fn clear_ca(&mut self, device: BdAddr) {
        if self.machine.connected_device() == Some(device) {
            self.machine.set_ca_suspended(false);
        }
        let mut owed = self.policy.ca_restore_devices().clone();
        owed.remove(device);
        self.policy.set_ca_restore_devices(owed);
        self.ca.clear(device);
    }
}

fn refuse(reply: oneshot::Sender<Outcome>, error: CommandError) {
    // A client that left no longer waits for its answer.
    reply.send(Outcome::Refused(error)).ok();
}

fn ca_write(enabled: bool) -> Vec<u8> {
    ControlCommand::switch(ControlId::CONVERSATIONAL_AWARENESS, enabled).encode()
}
