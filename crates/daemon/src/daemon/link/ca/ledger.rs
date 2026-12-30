//! What the CA restore record still has to say, handed to its writer one job at a time.

use std::collections::VecDeque;
use std::task::{Context, Poll};
use std::time::Duration;

use pods_core::command::Outcome;
use pods_proto::addr::BdAddr;
#[cfg(test)]
use tokio::sync::mpsc;
use tokio::sync::oneshot;

use crate::daemon::ca_restore_file::{Answer, Edits, Writer};
use crate::daemon::owner_file::Failures;

/// A client's CA write that waits: an off for its record to be cleared, any other for the off before it.
#[derive(Debug)]
pub(super) struct Waiting {
    pub(super) enabled: bool,
    pub(super) device: BdAddr,
    pub(super) reply: oneshot::Sender<Outcome>,
}

/// The job the writer has, and what waits for its end.
#[derive(Debug)]
pub(super) struct InFlight {
    pub(super) edits: Edits,
    pub(super) suspend: Option<BdAddr>,
    pub(super) off: Option<BdAddr>,
}

#[derive(Debug)]
pub(in crate::daemon::link) struct Ledger {
    /// Absent only without a record file, which a test may leave out.
    pub(super) writer: Option<Writer>,
    /// Startup could not read the record, and no job has since.
    pub(super) unread: bool,
    /// The record is to be read again, once.
    pub(super) load: bool,
    /// Changes the policy already counts on, kept until they are on disk.
    pub(super) wanted: Edits,
    /// The device whose off write waits for its record.
    pub(super) suspend: Option<BdAddr>,
    pub(super) waiting: VecDeque<Waiting>,
    pub(super) in_flight: Option<InFlight>,
    /// Set by a failed job while changes are still wanted.
    pub(super) retry: Option<Duration>,
    pub(super) failures: Failures<String>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            writer: None,
            unread: false,
            load: false,
            wanted: Edits::default(),
            suspend: None,
            waiting: VecDeque::new(),
            in_flight: None,
            retry: None,
            failures: Failures::new("ca restore: the record is saved again".to_owned()),
        }
    }
}

impl Ledger {
    /// Nothing is left to save, or the last try failed and the next one is a pause away.
    pub(in crate::daemon::link) fn settled(&self) -> bool {
        self.in_flight.is_none()
            && self.suspend.is_none()
            && self.waiting.is_empty()
            && (self.wanted.is_empty() || self.retry.is_some())
    }

    /// Puts the test in the disk's place, so a job ends only when the test answers it.
    #[cfg(test)]
    pub(in crate::daemon::link) fn hold(
        &mut self,
        unread: bool,
    ) -> (mpsc::Receiver<Edits>, mpsc::Sender<Answer>) {
        let (writer, jobs, answers) = Writer::held();
        self.writer = Some(writer);
        self.unread = unread;
        (jobs, answers)
    }

    #[cfg(test)]
    pub(in crate::daemon::link) fn in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    pub(in crate::daemon::link) fn deadline(&self) -> Option<Duration> {
        self.retry
            .filter(|_| self.in_flight.is_none() && !self.wanted.is_empty())
    }

    /// The stop gives a failing record one more try without the pause.
    pub(in crate::daemon::link) fn retry_now(&mut self) {
        self.retry = None;
    }

    pub(in crate::daemon::link) fn poll_answer(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Answer> {
        match &mut self.writer {
            Some(writer) if self.in_flight.is_some() => writer.poll_answer(context),
            _ => Poll::Pending,
        }
    }

    pub(super) fn clear(&mut self, device: BdAddr) {
        if self.writer.is_some() {
            self.wanted.clear(device);
            self.retry = None;
        }
    }

    pub(super) fn owe(&mut self, device: BdAddr) {
        if self.writer.is_some() {
            self.wanted.owe(device);
        }
    }

    /// False without a record file, so the caller refuses the suspension.
    pub(super) fn request_suspend(&mut self, device: BdAddr) -> bool {
        if self.writer.is_none() {
            return false;
        }
        let saving = self.in_flight.as_ref().and_then(|job| job.suspend);
        if saving == Some(device) {
            // The clear of the recording this save was first for must not follow it.
            self.wanted.forget(device);
        } else {
            self.suspend = Some(device);
        }
        true
    }

    /// Hands the writer everything due as one job, so no two jobs are ever out at once.
    pub(super) fn start_job(&mut self, now: Duration) {
        let Some(writer) = &mut self.writer else {
            return;
        };
        let off = self
            .waiting
            .front()
            .filter(|command| !command.enabled)
            .map(|command| command.device);
        let changes_due = !self.wanted.is_empty() && self.retry.is_none_or(|at| now >= at);
        let due = self.load || changes_due || off.is_some() || self.suspend.is_some();
        if self.in_flight.is_some() || !due {
            return;
        }
        // An off for the same device goes first, and ends the suspension if it succeeds.
        let suspend = self.suspend.take_if(|device| Some(*device) != off);
        if let Some(device) = suspend {
            // An older restore's clear must not follow this save, and is still due if the save never starts.
            self.wanted.forget(device);
        }
        let mut edits = self.wanted.clone();
        if let Some(device) = suspend {
            edits.owe(device);
        }
        if let Some(device) = off {
            edits.clear(device);
        }
        self.load = false;
        writer.submit(edits.clone());
        self.in_flight = Some(InFlight {
            edits,
            suspend,
            off,
        });
    }

    /// The off command its job was for, unless the link it was given on is gone.
    pub(super) fn take_off(&mut self, device: BdAddr) -> Option<oneshot::Sender<Outcome>> {
        self.waiting
            .pop_front_if(|command| !command.enabled && command.device == device)
            .map(|command| command.reply)
    }
}
