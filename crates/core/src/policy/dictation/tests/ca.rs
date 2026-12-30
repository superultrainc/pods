use pods_proto::awareness::Awareness;
use pods_proto::doap::{STOP_REASON_HOST, STOP_REASON_UNSOLICITED};
use pods_proto::ear::EarReport;
use pods_proto::model::Model;
use pods_samples::{MODEL_NUMBER, awareness_of};

use super::*;
use crate::policy::audio::{AudioFact, AudioRequest, Recorders};
use crate::policy::{MicFact, MicRequest, OpenId, Policy, UplinkRequest};

const MODE: Effect = Effect::Dictation(DictationRequest::Mode);
const MODE_OFF: Effect = Effect::Dictation(DictationRequest::ModeOff);
const START: Effect = Effect::Dictation(DictationRequest::Start);
const STOP: Effect = Effect::Dictation(DictationRequest::Stop {
    reason: STOP_REASON_HOST,
});
const UPLINK: Effect = Effect::Uplink(UplinkRequest::Start);
const REFUSED: Fact = Fact::Dictation(DictationFact::Refused {
    reason: STOP_REASON_UNSOLICITED,
});
const CA_DISABLED: Fact = Fact::Link(Signal::Awareness(Awareness::Disabled));
const SPOKEN: Recorders = Recorders {
    dictation: 1,
    other: 0,
};
const REPLY_MS: u64 = 13;
const WAIT_MS: u64 = 50;

struct Recording {
    policy: Policy,
    state: State,
    now: Duration,
    source: OpenId,
}

impl Recording {
    fn linked(ca_enabled: bool, model: Model) -> Self {
        let mut live = Self::idle(ca_enabled, model);
        drop(live.step(0, up()));
        assert_eq!(live.report(ca_enabled), []);
        live.arm();
        live
    }

    fn arm(&mut self) {
        drop(self.step(0, Fact::Dictation(DictationFact::Armed)));
        drop(self.step(0, Fact::Mic(MicFact::Up(self.source))));
    }

    fn trying(ca_enabled: bool, model: Model) -> Self {
        let mut live = Self::linked(ca_enabled, model);
        live.try_one();
        live
    }

    fn try_one(&mut self) {
        assert_eq!(self.start_recording(), [MODE]);
        assert_eq!(self.step(MODE_SETTLE_MS, Fact::Tick), [START]);
    }

    fn report(&mut self, enabled: bool) -> Vec<Effect> {
        self.step(0, Fact::Link(reported(enabled)))
    }

    /// An off report the link machine holds back, as it does the echo of a temporary off write.
    fn held_off_report(&mut self) -> Vec<Effect> {
        let held = Signal::ConversationalAwarenessReported {
            enabled: false,
            admitted: false,
        };
        self.step(0, Fact::Link(held))
    }

    /// Pair A reported on, then another pair took the link while the status still shows on.
    fn switched_pairs() -> Self {
        let mut live = Self::linked(true, Model::AirPodsPro3);
        live.state.connected = false;
        drop(live.step(1, Fact::Link(Signal::Down)));
        drop(live.step(
            1,
            Fact::Link(Signal::Lost {
                device: device(),
                down_at: None,
                worn_on_link: true,
            }),
        ));
        live.state.connected = true;
        drop(live.step(1, Fact::Link(Signal::Up { device: other() })));
        live
    }

    fn idle(ca_enabled: bool, model: Model) -> Self {
        let mut state = State {
            connected: true,
            conversational_awareness: ca_enabled,
            model,
            model_number: MODEL_NUMBER.to_owned(),
            ear: EarReport::from_in_ear(true, true),
            microphone: Microphone::new(MicPref::Auto),
            ..State::default()
        };
        state.mic_models.confirm(MODEL_NUMBER);
        Self {
            policy: Policy::default(),
            state,
            now: Duration::ZERO,
            source: OpenId::default(),
        }
    }

    fn step(&mut self, elapsed_ms: u64, fact: Fact) -> Vec<Effect> {
        self.now = self.now.saturating_add(Duration::from_millis(elapsed_ms));
        let mut effects = self.policy.step(&self.state, fact, self.now);
        for effect in &effects {
            if let Effect::Mic(MicRequest::Open { id, .. }) = effect {
                self.source = *id;
            }
        }
        effects.retain(|effect| !matches!(effect, Effect::Log(_)));
        effects
    }

    fn start_recording(&mut self) -> Vec<Effect> {
        drop(self.step(0, Fact::Audio(AudioFact::Recorders(SPOKEN))));
        self.step(0, Fact::Mic(MicFact::Recording(self.source, true)))
    }

    fn leave(&mut self, elapsed_ms: u64) -> Vec<Effect> {
        self.step(
            elapsed_ms,
            Fact::Mic(MicFact::Recording(self.source, false)),
        )
    }

    fn request_suspend(&mut self) {
        assert_eq!(
            self.step(1, REFUSED),
            [Effect::ConversationalAwareness(
                CaRequest::Suspend(device())
            )]
        );
        assert!(self.policy.ca_suspend_wanted(device(), self.now));
    }

    fn suspend(&mut self) {
        self.request_suspend();
        self.add_owed(device());
        self.policy.dictation_ca_suspend_sent(self.now);
    }

    /// Streams once with CA suspended and restores it.
    fn restored() -> Self {
        let mut live = Self::streaming();
        assert_eq!(live.leave(1), [STOP]);
        assert_eq!(
            live.step(1, Fact::Dictation(DictationFact::Ended)),
            [MODE_OFF]
        );
        assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [restore()]);
        live.policy.set_ca_restore_devices(CaRestore::default());
        live
    }

    fn add_owed(&mut self, address: BdAddr) {
        let mut owed = self.policy.ca_restore_devices().clone();
        owed.insert(address);
        self.policy.set_ca_restore_devices(owed);
    }

    fn streaming() -> Self {
        let mut live = Self::trying(true, Model::AirPodsPro3);
        live.suspend();
        assert_eq!(live.step(REPLY_MS, CA_DISABLED), [MODE]);
        assert_eq!(live.step(MODE_SETTLE_MS - 1, Fact::Tick), []);
        assert_eq!(live.step(1, Fact::Tick), [START]);
        assert_eq!(live.step(1, Fact::Dictation(DictationFact::Answered)), []);
        live.policy.show_mic(&mut live.state);
        assert_eq!(live.state.mic_dictation, MicDictation::Streaming);
        live
    }
}

fn reported(enabled: bool) -> Signal {
    Signal::ConversationalAwarenessReported {
        enabled,
        admitted: true,
    }
}

fn other() -> BdAddr {
    BdAddr::from([2, 0, 0, 0, 0, 2])
}

fn suspend_other() -> Effect {
    Effect::ConversationalAwareness(CaRequest::Suspend(other()))
}

fn restore() -> Effect {
    Effect::ConversationalAwareness(CaRequest::Restore(device()))
}

fn reconnect_restore() -> Effect {
    Effect::ConversationalAwareness(CaRequest::RestoreOnReconnect(device()))
}

fn clear() -> Effect {
    Effect::ConversationalAwareness(CaRequest::Clear(device()))
}

#[test]
fn refusal_with_ca_on_suspends_ca_and_retries_same_attempt() {
    let mut live = Recording::streaming();
    assert_eq!(live.leave(1), [STOP]);
    assert_eq!(
        live.step(1, Fact::Dictation(DictationFact::Ended)),
        [MODE_OFF]
    );
    assert!(live.policy.dictation_session_open());
    assert_eq!(live.step(MODE_SETTLE_MS - 1, Fact::Tick), []);
    assert_eq!(live.step(1, Fact::Tick), [restore()]);
    assert!(!live.policy.dictation_session_open());
}

#[test]
fn refusal_with_ca_on_retries_at_the_cap_without_a_speech_report() {
    let mut live = Recording::trying(true, Model::AirPodsPro3);
    live.request_suspend();
    // The cap counts from the off write, however long the record took to save.
    assert_eq!(live.step(CA_SAVE_WAIT_MS - 1, Fact::Tick), []);
    live.policy.dictation_ca_suspend_sent(live.now);
    assert!(!live.policy.ca_suspend_wanted(device(), live.now));
    assert_eq!(live.step(WAIT_MS - 1, Fact::Tick), []);
    assert_eq!(live.step(1, Fact::Tick), [MODE]);
    assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [START]);
}

#[test]
fn ca_changes_only_on_a_supported_model_with_ca_on_and_a_reason_six_refusal() {
    for (ca_enabled, model, elapsed, fact, wanted) in [
        (false, Model::AirPodsPro3, 1, REFUSED, &[MODE][..]),
        (true, Model::AirPods3, 1, REFUSED, &[MODE][..]),
        (
            true,
            Model::AirPodsPro3,
            1,
            Fact::Dictation(DictationFact::Answered),
            &[][..],
        ),
        (
            true,
            Model::AirPodsPro3,
            1,
            Fact::Dictation(DictationFact::Refused { reason: 9 }),
            &[][..],
        ),
        (
            true,
            Model::AirPodsPro3,
            DOAP_START_ANSWER_MS,
            Fact::Tick,
            &[STOP, MODE][..],
        ),
    ] {
        let mut live = Recording::trying(ca_enabled, model);
        assert_eq!(live.step(elapsed, fact), wanted);
    }
}

#[test]
fn try_two_still_refused_falls_back_once_and_restores_ca() {
    let mut live = Recording::trying(true, Model::AirPodsPro3);
    live.suspend();
    assert_eq!(live.step(REPLY_MS, CA_DISABLED), [MODE]);
    assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [START]);
    assert_eq!(live.step(1, REFUSED), [MODE_OFF]);
    assert_eq!(live.step(MODE_SETTLE_MS - 1, Fact::Tick), []);
    assert_eq!(
        live.step(1, Fact::Tick),
        [
            restore(),
            Effect::Audio(AudioRequest::CancelRestore),
            UPLINK
        ]
    );
    assert!(live.policy.mic_accepts_uplink());
}

#[test]
fn abort_during_waiting_ca_restores_without_another_start() {
    let mut live = Recording::trying(true, Model::AirPodsPro3);
    live.suspend();
    assert_eq!(live.leave(1), []);
    assert_eq!(live.step(REPLY_MS - 1, CA_DISABLED), [MODE_OFF]);
    assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [restore()]);
}

#[test]
fn a_recorder_back_inside_the_settle_starts_at_the_original_bound() {
    let mut live = Recording::linked(true, Model::AirPodsPro3);
    assert_eq!(live.start_recording(), [MODE]);
    assert_eq!(live.leave(40), []);
    assert_eq!(live.start_recording(), []);
    assert_eq!(live.step(MODE_SETTLE_MS - 41, Fact::Tick), []);
    assert_eq!(live.step(1, Fact::Tick), [START]);
}

#[test]
fn a_returning_recorder_keeps_the_inhibitor_wait() {
    for resolves in [false, true] {
        let mut live = Recording::linked(true, Model::AirPodsPro3);
        assert_eq!(live.start_recording(), [MODE]);
        live.policy.set_dictation_inhibit_pending(true);
        assert_eq!(live.leave(40), []);
        assert_eq!(live.start_recording(), []);
        assert_eq!(live.step(MODE_SETTLE_MS - 40, Fact::Tick), []);
        assert_eq!(live.step(INHIBIT_WAIT_MS - 1, Fact::Tick), []);
        if resolves {
            live.policy.set_dictation_inhibit_pending(false);
        }
        assert_eq!(live.step(u64::from(!resolves), Fact::Tick), [START]);
    }
}

#[test]
fn a_recorder_back_during_retry_settle_gets_fresh_tries() {
    let mut live = Recording::trying(false, Model::AirPodsPro3);
    assert_eq!(live.step(1, REFUSED), [MODE]);
    assert_eq!(live.leave(40), []);
    assert_eq!(live.start_recording(), []);
    assert_eq!(live.step(MODE_SETTLE_MS - 40, Fact::Tick), [START]);
    assert_eq!(live.step(1, REFUSED), [MODE]);
}

#[test]
fn a_recorder_back_inside_the_ca_wait_keeps_the_suspension() {
    let mut live = Recording::trying(true, Model::AirPodsPro3);
    live.suspend();
    assert_eq!(live.leave(5), []);
    assert_eq!(live.start_recording(), []);
    assert_eq!(live.step(REPLY_MS - 5, CA_DISABLED), [MODE]);
    assert_eq!(live.step(MODE_SETTLE_MS - 1, Fact::Tick), []);
    assert_eq!(live.step(1, Fact::Tick), [START]);
    assert_eq!(live.step(1, REFUSED), [MODE]);
}

#[test]
fn only_the_disabled_report_retries_before_the_ca_wait_cap() {
    for level in [0x04, 0x08, 0x09] {
        let mut live = Recording::trying(true, Model::AirPodsPro3);
        live.suspend();
        let report = pods_proto::awareness::parse(&awareness_of(level)).unwrap();
        let fact = Fact::Link(Signal::Awareness(report));
        if level == 0x08 {
            assert_eq!(live.step(REPLY_MS, fact), [MODE]);
        } else {
            assert_eq!(live.step(REPLY_MS, fact), []);
            assert_eq!(live.step(WAIT_MS - REPLY_MS - 1, Fact::Tick), []);
            assert_eq!(live.step(1, Fact::Tick), [MODE]);
        }
        assert_eq!(live.step(MODE_SETTLE_MS - 1, Fact::Tick), []);
        assert_eq!(live.step(1, Fact::Tick), [START]);
    }
}

#[test]
fn back_to_back_recordings_reuse_the_suspension() {
    let mut live = Recording::streaming();
    assert_eq!(live.leave(1), [STOP]);
    assert_eq!(
        live.step(1, Fact::Dictation(DictationFact::Ended)),
        [MODE_OFF]
    );
    assert_eq!(live.step(30, Fact::Tick), []);
    assert_eq!(live.start_recording(), [MODE]);
    assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [START]);
    assert_eq!(live.step(1, Fact::Dictation(DictationFact::Answered)), []);
    assert_eq!(live.leave(1), [STOP]);
    assert_eq!(
        live.step(1, Fact::Dictation(DictationFact::Ended)),
        [MODE_OFF]
    );
    assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [restore()]);
}

#[test]
fn explicit_ca_off_and_on_both_cancel_the_restore() {
    for enabled in [false, true] {
        let mut live = Recording::streaming();
        live.state.conversational_awareness = enabled;
        assert_eq!(
            live.step(0, Fact::Link(Signal::UserConversationalAwareness(enabled))),
            [clear()]
        );
        assert_eq!(live.leave(1), [STOP]);
        assert_eq!(
            live.step(0, Fact::Dictation(DictationFact::Ended)),
            [MODE_OFF]
        );
        assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), []);
    }
}

#[test]
fn exit_and_sleep_flush_after_mode_off_and_hold_the_session_until_then() {
    for fact in [Fact::Exit, Fact::Sleep(SleepEdge::Sleeping)] {
        let exit = matches!(fact, Fact::Exit);
        let mut live = Recording::streaming();
        let leaving = live.step(0, fact);
        assert!(leaving.contains(&STOP), "{leaving:?}");
        assert!(!leaving.contains(&Effect::Exited), "{leaving:?}");
        assert!(live.policy.dictation_session_open());
        let effects = live.step(1, Fact::Dictation(DictationFact::Ended));
        assert_eq!(effects.first(), Some(&MODE_OFF), "{effects:?}");
        assert_eq!(effects.get(1), Some(&restore()), "{effects:?}");
        assert_eq!(effects.contains(&Effect::Exited), exit, "{effects:?}");
        assert!(!live.policy.dictation_session_open());
    }
}

#[test]
fn exit_and_sleep_before_the_retry_streams_restore_ca_without_a_start() {
    for settling in [false, true] {
        for fact in [Fact::Exit, Fact::Sleep(SleepEdge::Sleeping)] {
            let exit = matches!(fact, Fact::Exit);
            let mut live = Recording::trying(true, Model::AirPodsPro3);
            live.suspend();
            if settling {
                assert_eq!(live.step(REPLY_MS, CA_DISABLED), [MODE]);
            }
            let mut effects = live.step(1, fact);
            if settling && exit {
                assert!(!effects.contains(&MODE_OFF), "{effects:?}");
                assert!(live.policy.dictation_session_open());
                effects = live.step(MODE_SETTLE_MS - 1, Fact::Tick);
            }
            let sent: Vec<_> = effects
                .iter()
                .filter(|effect| [MODE_OFF, restore(), START].contains(effect))
                .collect();
            assert_eq!(sent, [&MODE_OFF, &restore()]);
            assert_eq!(effects.contains(&Effect::Exited), exit, "{effects:?}");
            assert!(!live.policy.dictation_session_open());
        }
    }
}

#[test]
fn exit_and_sleep_also_flush_an_already_pending_restore() {
    for fact in [Fact::Exit, Fact::Sleep(SleepEdge::Sleeping)] {
        let exit = matches!(fact, Fact::Exit);
        let mut live = Recording::streaming();
        assert_eq!(live.leave(1), [STOP]);
        assert_eq!(
            live.step(1, Fact::Dictation(DictationFact::Ended)),
            [MODE_OFF]
        );
        assert!(live.policy.dictation_session_open());
        let effects = live.step(1, fact);
        let restored = effects
            .iter()
            .position(|effect| *effect == restore())
            .unwrap();
        let exited = effects.iter().position(|effect| *effect == Effect::Exited);
        assert_eq!(exited.is_some(), exit, "{effects:?}");
        assert!(exited.is_none_or(|at| restored < at), "{effects:?}");
        assert!(!live.policy.dictation_session_open());
    }
}

#[test]
fn reconnect_uses_only_the_owed_devices_report_or_probe_deadline() {
    let other = other();
    for (model, report, wanted) in [
        (Model::AirPodsPro3, Some(true), clear()),
        (Model::AirPodsPro3, Some(false), reconnect_restore()),
        (Model::AirPodsPro3, None, reconnect_restore()),
        (Model::Unknown, None, reconnect_restore()),
    ] {
        let mut idle = Recording::idle(true, model);
        idle.add_owed(device());
        drop(idle.step(0, Fact::Link(Signal::Up { device: other })));
        assert_eq!(idle.step(1000, Fact::Tick), []);
        assert_eq!(idle.report(false), []);
        assert_eq!(idle.policy.forget_ca_restore(other), None);
        assert_eq!(idle.policy.forget_ca_restore(device()), Some(clear()));
        drop(idle.step(0, Fact::Link(Signal::Down)));
        drop(idle.step(0, up()));
        assert_eq!(idle.step(999, Fact::Tick), []);
        let effects = if let Some(enabled) = report {
            idle.report(enabled)
        } else {
            idle.step(1, Fact::Tick)
        };
        assert_eq!(effects, [wanted]);
        assert_eq!(idle.step(1000, Fact::Tick), []);
    }
}

#[test]
fn disk_persist_failure_reissues_mode_without_requesting_ca_again() {
    let mut live = Recording::trying(true, Model::AirPodsPro3);
    assert_eq!(
        live.step(1, REFUSED),
        [Effect::ConversationalAwareness(
            CaRequest::Suspend(device())
        )]
    );
    assert_eq!(
        live.step(2, Fact::Dictation(DictationFact::CaSuspendFailed)),
        [MODE]
    );
    assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [START]);
    assert_eq!(live.step(1, REFUSED), [MODE_OFF]);
    assert!(!live.policy.dictation_session_open());
}

#[test]
fn bearer_loss_clears_mode_then_restores_ca_before_the_uplink() {
    let mut live = Recording::streaming();
    assert_eq!(
        live.step(1, Fact::Dictation(DictationFact::BearerLost)),
        [MODE_OFF]
    );
    assert!(live.policy.dictation_session_open());
    assert_eq!(
        live.step(MODE_SETTLE_MS, Fact::Tick),
        [
            restore(),
            Effect::Audio(AudioRequest::CancelRestore),
            UPLINK
        ]
    );
}

#[test]
fn control_loss_keeps_the_restore_owed_for_the_next_connection() {
    let mut live = Recording::streaming();
    live.state.connected = false;
    let effects = live.step(1, Fact::Link(Signal::Down));
    assert!(!effects.contains(&restore()));
    assert!(!live.policy.dictation_session_open());
    live.state.connected = true;
    drop(live.step(1000, up()));
    assert_eq!(live.held_off_report(), [reconnect_restore()]);
}

#[test]
fn another_pairs_ca_never_authorizes_a_suspension() {
    for late_report in [false, true] {
        let mut live = Recording::switched_pairs();
        live.arm();
        live.try_one();
        assert_eq!(live.step(1, REFUSED), [MODE]);
        if late_report {
            live.state.conversational_awareness = false;
            assert_eq!(live.report(false), []);
        }
        assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [START]);
        assert_eq!(live.step(1, Fact::Dictation(DictationFact::Answered)), []);
        assert_eq!(live.leave(1), [STOP]);
        assert_eq!(
            live.step(1, Fact::Dictation(DictationFact::Ended)),
            [MODE_OFF]
        );
        assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), []);
    }
}

#[test]
fn a_report_or_a_user_write_on_this_link_settles_whether_ca_may_be_suspended() {
    let written = Signal::UserConversationalAwareness;
    for (signals, wanted) in [
        (vec![reported(true)], suspend_other()),
        (vec![written(true)], suspend_other()),
        (vec![reported(false), written(true)], suspend_other()),
        (vec![reported(true), reported(false)], MODE),
        (vec![reported(true), written(false)], MODE),
    ] {
        let mut live = Recording::switched_pairs();
        for signal in &signals {
            assert_eq!(live.step(0, Fact::Link(signal.clone())), []);
        }
        live.arm();
        live.try_one();
        assert_eq!(live.step(1, REFUSED), [wanted], "{signals:?}");
    }
}

#[test]
fn a_report_from_an_opening_that_never_came_up_is_not_kept() {
    let mut live = Recording::idle(true, Model::AirPodsPro3);
    drop(live.report(true));
    drop(live.step(0, up()));
    live.arm();
    live.try_one();
    assert_eq!(live.step(1, REFUSED), [MODE]);
}

#[test]
fn an_off_echo_during_the_suspension_leaves_the_next_one_allowed() {
    let mut live = Recording::streaming();
    assert_eq!(live.held_off_report(), []);
    assert_eq!(live.leave(1), [STOP]);
    assert_eq!(
        live.step(1, Fact::Dictation(DictationFact::Ended)),
        [MODE_OFF]
    );
    assert_eq!(live.held_off_report(), []);
    assert_eq!(live.step(MODE_SETTLE_MS, Fact::Tick), [restore()]);
    live.policy.set_ca_restore_devices(CaRestore::default());
    live.try_one();
    live.suspend();
}

#[test]
fn a_reconnect_restore_allows_a_suspension_on_the_same_link() {
    for reported in [false, true] {
        let mut live = Recording::idle(true, Model::AirPodsPro3);
        live.add_owed(device());
        drop(live.step(0, up()));
        let effects = if reported {
            live.report(false)
        } else {
            live.step(1000, Fact::Tick)
        };
        assert_eq!(effects, [reconnect_restore()]);
        live.policy.set_ca_restore_devices(CaRestore::default());
        live.arm();
        live.try_one();
        live.suspend();
    }
}

#[test]
fn a_held_off_echo_after_the_restore_still_lets_the_next_refusal_suspend_ca() {
    let mut live = Recording::restored();
    assert_eq!(live.held_off_report(), []);
    live.try_one();
    live.suspend();
}

#[test]
fn an_off_report_taken_after_the_restore_ends_later_suspensions() {
    let mut live = Recording::restored();
    assert_eq!(live.held_off_report(), []);
    // The status is left on, so only what this link last reported can refuse the suspension.
    assert_eq!(live.report(false), []);
    live.try_one();
    assert_eq!(live.step(1, REFUSED), [MODE]);
}

#[test]
fn whatever_ends_the_save_first_leaves_ca_alone_with_nothing_to_restore() {
    let written = Signal::UserConversationalAwareness;
    let failed = Fact::Dictation(DictationFact::CaSuspendFailed);
    let gone = Fact::Mic(MicFact::Recording(OpenId::default(), false));
    for (elapsed, fact, wanted) in [
        (1, failed, MODE),
        (1, CA_DISABLED, MODE),
        (1, Fact::Link(written(false)), MODE),
        (1, Fact::Link(written(true)), MODE),
        (1, Fact::Link(reported(false)), MODE),
        (CA_SAVE_WAIT_MS, Fact::Tick, MODE),
        (1, gone, MODE_OFF),
        (1, Fact::Sleep(SleepEdge::Sleeping), MODE_OFF),
        (1, Fact::Exit, MODE_OFF),
    ] {
        let mut live = Recording::trying(true, Model::AirPodsPro3);
        live.request_suspend();
        let effects = if matches!(fact, Fact::Mic(_)) {
            live.leave(elapsed)
        } else {
            live.step(elapsed, fact.clone())
        };
        assert!(effects.contains(&wanted), "{fact:?}: {effects:?}");
        assert!(
            !live.policy.ca_suspend_wanted(device(), live.now),
            "{fact:?}"
        );
        let ended = live.leave(MODE_SETTLE_MS);
        let settled = live.step(MODE_SETTLE_MS, Fact::Tick);
        for effect in effects.iter().chain(&ended).chain(&settled) {
            assert!(
                !matches!(effect, Effect::ConversationalAwareness(_)),
                "{fact:?}: {effect:?}"
            );
        }
        assert!(!live.policy.dictation_session_open(), "{fact:?}");
    }
}

#[test]
fn a_save_that_ends_at_its_deadline_is_too_late_even_before_the_timer_is_served() {
    let mut live = Recording::trying(true, Model::AirPodsPro3);
    live.request_suspend();
    let wait = Duration::from_millis(CA_SAVE_WAIT_MS);
    let last = wait.saturating_sub(Duration::from_millis(1));
    for (waited, wanted) in [(last, true), (wait, false)] {
        let at = live.now.saturating_add(waited);
        assert_eq!(live.policy.ca_suspend_wanted(device(), at), wanted);
    }
}

#[test]
fn a_link_lost_during_the_save_cancels_the_off_write_for_good() {
    let mut live = Recording::trying(true, Model::AirPodsPro3);
    live.request_suspend();
    live.state.connected = false;
    drop(live.step(1, Fact::Link(Signal::Down)));
    assert!(!live.policy.ca_suspend_wanted(device(), live.now));
    live.state.connected = true;
    drop(live.step(1, up()));
    assert!(!live.policy.ca_suspend_wanted(device(), live.now));
}

#[test]
fn a_record_read_after_the_link_came_up_settles_as_a_reconnect_would() {
    let owe = CaRequest::RestoreOnReconnect(device());
    for (report, wanted) in [
        (Some(true), Some(CaRequest::Clear(device()))),
        (Some(false), Some(owe)),
        (None, None),
    ] {
        let mut live = Recording::idle(true, Model::AirPodsPro3);
        drop(live.step(0, up()));
        if let Some(enabled) = report {
            assert_eq!(live.report(enabled), []);
        }
        assert_eq!(live.policy.ca_restore_adopted(live.now), None);
        live.add_owed(device());
        assert_eq!(live.policy.ca_restore_adopted(live.now), wanted);
        let probed = live.step(1000, Fact::Tick);
        let expected = report.is_none().then(reconnect_restore);
        assert_eq!(probed, Vec::from_iter(expected), "{report:?}");
    }
}
