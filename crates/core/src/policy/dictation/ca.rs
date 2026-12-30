//! Temporary Conversation Awareness suspension borrows the second `DoAP` start.

use std::time::Duration;

use pods_proto::addr::BdAddr;

use super::{DictationFact, DictationRequest, MODE_SETTLE_MS};
use crate::ca_restore::CaRestore;
use crate::link::Signal;
use crate::policy::{Effect, Fact};
use crate::state::State;

pub(super) const CA_SUSPEND_SETTLE_MS: u64 = 50;
/// The longest a recording waits for the restore record to reach the disk before it goes on with CA left on.
pub const CA_SAVE_WAIT_MS: u64 = 2000;
const CA_RECONNECT_PROBE_MS: u64 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaRequest {
    Suspend(BdAddr),
    Restore(BdAddr),
    RestoreOnReconnect(BdAddr),
    Clear(BdAddr),
}

#[derive(Debug, Default)]
pub(super) struct CaSuspend {
    device: Option<BdAddr>,
    /// The switch as this link reported or was sent it, since the status can still show the last pair's.
    link_ca: Option<bool>,
    phase: Phase,
    owed: CaRestore,
}

#[derive(Debug, Clone, Copy, Default)]
enum Phase {
    #[default]
    Idle,
    /// The restore record is being saved and nothing was sent, so there is nothing to restore yet.
    Saving,
    Suspending,
    Suspended,
    RestorePending {
        at: Duration,
    },
    Probe {
        until: Duration,
    },
}

impl CaSuspend {
    pub(super) fn owed(&self) -> &CaRestore {
        &self.owed
    }

    pub(super) fn set_owed(&mut self, owed: CaRestore) {
        self.owed = owed;
    }

    pub(super) fn eligible(&self, state: &State) -> Option<BdAddr> {
        self.device.filter(|device| {
            matches!(self.phase, Phase::Idle)
                && !self.owed.contains(*device)
                && self.link_ca == Some(true)
                && state.connected
                && state.conversational_awareness
                && state.capabilities().conversational_awareness
        })
    }

    pub(super) fn step(
        &mut self,
        fact: &Fact,
        now: Duration,
        flush: bool,
        effects: &mut Vec<Effect>,
    ) {
        use Phase::{Idle, Probe, RestorePending};
        match fact {
            Fact::Link(Signal::Up { device }) => {
                self.device = Some(*device);
                self.phase = if self.owed.contains(*device) {
                    probe(now)
                } else {
                    Idle
                };
            }
            Fact::Link(Signal::Down | Signal::Lost { .. }) => {
                self.device = None;
                self.link_ca = None;
                self.phase = Idle;
            }
            Fact::Link(Signal::UserConversationalAwareness(enabled)) => {
                if let Some(device) = self.device {
                    self.link_ca = Some(*enabled);
                    effects.extend(self.cancel(device));
                }
            }
            // The link machine repeats a report from the opening right after `Up`, so none is lost here.
            Fact::Link(Signal::ConversationalAwarenessReported { enabled, admitted })
                if self.device.is_some() && *admitted =>
            {
                self.link_ca = Some(*enabled);
            }
            Fact::Dictation(DictationFact::CaSuspendFailed)
                if matches!(self.phase, Phase::Saving) =>
            {
                self.phase = Idle;
            }
            Fact::Link(_)
            | Fact::Changed
            | Fact::Sleep(_)
            | Fact::Tick
            | Fact::Audio(_)
            | Fact::Paused(..)
            | Fact::PauseCut(_)
            | Fact::Advert(_)
            | Fact::Monitor(_)
            | Fact::Mic(_)
            | Fact::Dictation(_)
            | Fact::Exit => {}
        }
        let Some(device) = self.device else {
            return;
        };
        let request = match (self.phase, fact) {
            // The raw value counts here, since the link machine holds an owed device's off report back.
            (Probe { .. }, Fact::Link(Signal::ConversationalAwarenessReported { enabled, .. })) => {
                if *enabled {
                    CaRequest::Clear(device)
                } else {
                    CaRequest::RestoreOnReconnect(device)
                }
            }
            // Only a device that supports CA is ever owed, and its model can still be unread here.
            (Probe { until }, _) if now >= until => CaRequest::RestoreOnReconnect(device),
            (RestorePending { at }, _) if now >= at || flush => CaRequest::Restore(device),
            _ => return,
        };
        if matches!(request, CaRequest::RestoreOnReconnect(_)) {
            // A write that fails closes the channel, which forgets this again.
            self.link_ca = Some(true);
        }
        self.phase = Idle;
        effects.push(Effect::ConversationalAwareness(request));
    }

    pub(super) fn observe_session_effects(
        &mut self,
        first_effect: usize,
        now: Duration,
        flush: bool,
        effects: &mut Vec<Effect>,
    ) {
        let mut restore = None;
        for effect in effects.iter().skip(first_effect) {
            match effect {
                Effect::ConversationalAwareness(CaRequest::Suspend(_)) => {
                    self.phase = Phase::Saving;
                }
                Effect::Dictation(DictationRequest::Mode | DictationRequest::ModeOff)
                    if matches!(self.phase, Phase::Saving) =>
                {
                    self.phase = Phase::Idle;
                }
                Effect::Dictation(DictationRequest::Mode)
                    if matches!(
                        self.phase,
                        Phase::Suspending | Phase::Suspended | Phase::RestorePending { .. }
                    ) =>
                {
                    self.phase = Phase::Suspended;
                }
                Effect::Dictation(DictationRequest::ModeOff)
                    if matches!(self.phase, Phase::Suspending | Phase::Suspended) =>
                {
                    if flush {
                        restore = self.device;
                        self.phase = Phase::Idle;
                    } else {
                        self.phase = Phase::RestorePending {
                            at: mode_off_at(now),
                        };
                    }
                }
                Effect::Notify(_)
                | Effect::Wake
                | Effect::Audio(_)
                | Effect::StoreKeys(_)
                | Effect::Media(_)
                | Effect::Monitor(_)
                | Effect::Uplink(_)
                | Effect::Mic(_)
                | Effect::ResyncMic
                | Effect::Dictation(_)
                | Effect::ConversationalAwareness(_)
                | Effect::Log(_)
                | Effect::Exited => {}
            }
        }
        if let Some(device) = restore {
            effects.push(Effect::ConversationalAwareness(CaRequest::Restore(device)));
        }
    }

    /// Whether the off write for `device` may still go out once its record is saved.
    pub(super) fn suspend_wanted(&self, device: BdAddr) -> bool {
        matches!(self.phase, Phase::Saving) && self.device == Some(device)
    }

    pub(super) fn suspend_sent(&mut self) {
        if matches!(self.phase, Phase::Saving) {
            self.phase = Phase::Suspending;
        }
    }

    /// For a record first read with the link up: a report already taken decides, else the probe waits for one.
    pub(super) fn adopted(&mut self, now: Duration) -> Option<CaRequest> {
        let device = self
            .device
            .filter(|device| matches!(self.phase, Phase::Idle) && self.owed.contains(*device))?;
        match self.link_ca {
            Some(true) => Some(CaRequest::Clear(device)),
            Some(false) => {
                self.link_ca = Some(true);
                Some(CaRequest::RestoreOnReconnect(device))
            }
            None => {
                self.phase = probe(now);
                None
            }
        }
    }

    pub(super) fn mode_off_sent(&mut self, now: Duration) {
        if let Phase::RestorePending { at } = &mut self.phase {
            *at = mode_off_at(now);
        }
    }

    pub(super) fn session_open(&self) -> bool {
        matches!(
            self.phase,
            Phase::Suspending | Phase::Suspended | Phase::RestorePending { .. }
        )
    }

    pub(super) fn deadline(&self) -> Option<Duration> {
        match self.phase {
            Phase::RestorePending { at } | Phase::Probe { until: at } => Some(at),
            Phase::Idle | Phase::Saving | Phase::Suspending | Phase::Suspended => None,
        }
    }

    pub(super) fn cancel(&mut self, device: BdAddr) -> Option<Effect> {
        if self.device == Some(device) {
            self.phase = Phase::Idle;
        }
        self.owed
            .contains(device)
            .then_some(Effect::ConversationalAwareness(CaRequest::Clear(device)))
    }
}

fn probe(now: Duration) -> Phase {
    Phase::Probe {
        until: now.saturating_add(Duration::from_millis(CA_RECONNECT_PROBE_MS)),
    }
}

fn mode_off_at(now: Duration) -> Duration {
    now.saturating_add(Duration::from_millis(MODE_SETTLE_MS))
}
