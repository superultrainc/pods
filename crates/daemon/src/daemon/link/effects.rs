//! Runs the policy's effects after publishing a driver turn.

use pods_core::link::Event;
use pods_core::policy::{DictationRequest, Effect, UplinkRequest};
use pods_proto::doap::{doap_mode_off, doap_mode_on};

use super::super::{audio, keys, log, mic, notify, sleep};
use super::Driver;

impl Driver {
    pub(super) fn route_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            self.route(effect);
        }
        self.release_inhibitor();
    }

    /// Sleep waits for the session's end and for the CA record the restore cleared.
    pub(super) fn release_inhibitor(&mut self) {
        if !self.policy.dictation_session_open() && self.ca.settled() {
            self.dictation_inhibitor = None;
        }
    }

    /// After the step's own publish and actions, so a wake is a step of its own.
    pub(super) fn route(&mut self, effect: Effect) {
        match effect {
            Effect::Notify(notice) => notify::offer(&self.outlets.notices, notice),
            Effect::Wake => self.step(Event::Resumed),
            Effect::Audio(request) => audio::offer(&self.outlets.audio, request),
            Effect::StoreKeys(keys) => keys::offer(&self.outlets.keys, keys),
            Effect::Media(request) => self.outlets.media.offer(request),
            Effect::Monitor(wanted) => drop(self.outlets.monitor.send_replace(wanted)),
            Effect::Uplink(request) => {
                if request == UplinkRequest::Start {
                    self.outlets.tap.arm();
                }
                self.send(request.sdu());
            }
            Effect::Mic(request) => {
                mic::offer(&self.outlets.mic, request, self.machine.connected_device());
            }
            Effect::ResyncMic => {
                if let Some(reader) = self.outlets.mic_reader.borrow().as_ref() {
                    reader.request();
                }
            }
            Effect::Dictation(DictationRequest::Mode) => {
                self.send(&doap_mode_on());
                self.policy.dictation_mode_sent(self.started.elapsed());
                if self.dictation_inhibitor.is_none() {
                    self.dictation_inhibitor = sleep::inhibit(&self.outlets.sleep_bus);
                    self.policy
                        .set_dictation_inhibit_pending(self.dictation_inhibitor.is_some());
                }
            }
            Effect::Dictation(DictationRequest::ModeOff) => {
                self.send(&doap_mode_off());
                self.policy.dictation_mode_off_sent(self.started.elapsed());
                self.outlets.tap.end_dictation();
            }
            Effect::Dictation(request) => self.outlets.dictation.offer(request),
            Effect::ConversationalAwareness(request) => self.route_ca(request),
            Effect::Log(line) => log(&line),
            Effect::Exited => {
                if let Some(exit) = &mut self.exit {
                    exit.exited = true;
                    self.ca.retry_now();
                }
            }
        }
    }
}
