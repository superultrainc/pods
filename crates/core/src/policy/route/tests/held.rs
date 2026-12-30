//! Route rows for a span decided on the list held across a pause of the node: what ends it, and what does not.

use super::*;
use crate::policy::dictation::DOAP_START_TRIES;
use crate::state::MicCode;

const DECIDED_AT: Duration = Duration::from_millis(ROUTE_WAIT_MS);

/// A span on `held` whose node paused and ran again with no new list, decided at the deadline.
fn resumed(held: Recorders, route: Route) -> (SecondSpan, State) {
    let (mut policy, state) = waiting_for_recorders(held, route);
    drop(policy.step(&state, Fact::Tick, DECIDED_AT));
    assert_eq!(policy.edge.route(), Some(route));
    assert!(policy.mic_recording());
    (policy, state)
}

fn empty() -> Fact {
    Fact::Audio(AudioFact::Recorders(Recorders::default()))
}

/// The node pauses and runs again under the span, with no list between.
fn pause_and_run(policy: &mut SecondSpan, state: &State) {
    let id = OpenId::default();
    for running in [false, true] {
        let fact = Fact::Mic(MicFact::Recording(id, running));
        drop(policy.step(state, fact, DECIDED_AT));
    }
}

#[test]
fn the_list_emptying_ends_a_span_on_its_held_list() {
    for (held, route) in [(DICTATION, Route::Dictation), (CALL, Route::Uplink)] {
        let (mut policy, state) = resumed(held, route);
        drop(policy.step(&state, empty(), DECIDED_AT));
        assert!(
            !policy.mic_recording(),
            "the recorder the held list named left, {route:?}"
        );
        assert_eq!(policy.edge.route(), None, "{route:?}");
    }
}

#[test]
fn a_dictation_on_its_held_list_stops_when_the_list_empties() {
    let (mut policy, mut state) = resumed(DICTATION, Route::Dictation);
    let effects = policy.step(&state, Fact::Tick, STREAMING_AT);
    assert!(effects.contains(&Effect::Dictation(DictationRequest::Start)));
    let answered = Fact::Dictation(DictationFact::Answered);
    drop(policy.step(&state, answered, STREAMING_AT));
    policy.show_mic(&mut state);
    assert_eq!(state.mic_dictation, MicDictation::Streaming);
    assert_eq!(state.microphone.code(), MicCode::Recording);

    let effects = policy.step(&state, empty(), STREAMING_AT);
    let stop = Effect::Dictation(DictationRequest::Stop {
        reason: STOP_REASON_HOST,
    });
    assert!(
        effects.contains(&stop),
        "the empty list must send STOP: {effects:?}"
    );
    assert!(effects.contains(&Effect::Log("dictation: stop sent (left)".to_owned())));
    policy.show_mic(&mut state);
    assert_eq!(state.mic_dictation, MicDictation::Stopping);
    assert_eq!(state.microphone.code(), MicCode::Ready);
}

#[test]
fn a_call_on_its_held_list_reads_live_when_the_list_empties() {
    let (mut policy, mut state) = waiting_for_recorders(CALL, Route::Uplink);
    let running = Fact::Link(Signal::Uplink(UplinkState::Running));
    drop(policy.step(&state, running, Duration::ZERO));
    drop(policy.step(&state, Fact::Tick, DECIDED_AT));
    assert_eq!(policy.edge.route(), Some(Route::Uplink));
    policy.show_mic(&mut state);
    assert_eq!(state.microphone.code(), MicCode::Recording);

    drop(policy.step(&state, empty(), DECIDED_AT));
    policy.show_mic(&mut state);
    assert_eq!(state.microphone.code(), MicCode::Live);
}

#[test]
fn a_recorder_returning_after_the_held_list_emptied_opens_a_new_span() {
    let (mut policy, state) = resumed(DICTATION, Route::Dictation);
    drop(policy.step(&state, empty(), DECIDED_AT));
    assert_eq!(policy.edge.route(), None);

    let off = DECIDED_AT + Duration::from_millis(MODE_SETTLE_MS);
    assert!(
        policy
            .step(&state, Fact::Tick, off)
            .contains(&Effect::Dictation(DictationRequest::ModeOff))
    );
    let back = DECIDED_AT + Duration::from_secs(2);
    let list = Fact::Audio(AudioFact::Recorders(DICTATION));
    let effects = policy.step(&state, list, back);
    let route = Effect::Log("mic: route dictation (1 recorders)".to_owned());
    assert!(
        effects.contains(&route),
        "the returning recorder must get a route: {effects:?}"
    );
    assert!(effects.contains(&Effect::ResyncMic));
    assert!(effects.contains(&Effect::Dictation(DictationRequest::Mode)));
    assert_eq!(policy.edge.route(), Some(Route::Dictation));
    assert!(policy.mic_recording());
    let settled = back + Duration::from_millis(MODE_SETTLE_MS);
    let effects = policy.step(&state, Fact::Tick, settled);
    assert!(effects.contains(&Effect::Dictation(DictationRequest::Start)));
}

#[test]
fn a_span_on_its_held_list_ends_only_with_its_last_recorder() {
    let (mut policy, state) = resumed(DICTATION, Route::Dictation);
    let joined = Recorders {
        dictation: 1,
        other: 1,
    };
    for list in [joined, CALL] {
        drop(policy.step(&state, Fact::Audio(AudioFact::Recorders(list)), DECIDED_AT));
        assert!(policy.mic_recording(), "{list:?}");
        assert_eq!(policy.edge.route(), Some(Route::Dictation), "{list:?}");
    }
    drop(policy.step(&state, empty(), DECIDED_AT));
    assert!(!policy.mic_recording());
    assert_eq!(policy.edge.route(), None);
}

#[test]
fn another_pause_under_a_span_on_its_held_list_resumes_it_at_the_deadline() {
    let (mut policy, state) = resumed(CALL, Route::Uplink);
    pause_and_run(&mut policy, &state);
    assert_eq!(policy.edge.route(), None);
    let again = DECIDED_AT + Duration::from_millis(ROUTE_WAIT_MS);
    assert_eq!(policy.edge.deadline(), Some(again));
    drop(policy.step(&state, Fact::Tick, again));
    assert_eq!(policy.edge.route(), Some(Route::Uplink));

    let later = again + Duration::from_secs(1);
    drop(policy.step(&state, Fact::Tick, later));
    assert!(policy.mic_recording(), "no list came, so the span holds");
    drop(policy.step(&state, empty(), later));
    assert!(!policy.mic_recording());
}

#[test]
fn an_empty_list_keeps_the_wait_after_a_span_on_its_held_list() {
    let (mut policy, state) = resumed(CALL, Route::Uplink);
    pause_and_run(&mut policy, &state);
    drop(policy.step(&state, empty(), DECIDED_AT));
    assert_eq!(policy.edge.route(), None);
    let again = DECIDED_AT + Duration::from_millis(ROUTE_WAIT_MS);
    assert_eq!(policy.edge.deadline(), Some(again));
    assert!(policy.mic_recording());
    drop(policy.step(&state, Fact::Tick, again));
    assert_eq!(policy.edge.route(), Some(Route::Dictation));
}

#[test]
fn a_fallback_inside_a_span_on_its_held_list_still_ends_with_the_list() {
    use pods_proto::doap::STOP_REASON_UNSOLICITED;

    let (mut policy, state) = resumed(DICTATION, Route::Dictation);
    let mut at = DECIDED_AT;
    for _ in 0..DOAP_START_TRIES {
        at += Duration::from_millis(MODE_SETTLE_MS);
        let effects = policy.step(&state, Fact::Tick, at);
        assert!(effects.contains(&Effect::Dictation(DictationRequest::Start)));
        let refused = Fact::Dictation(DictationFact::Refused {
            reason: STOP_REASON_UNSOLICITED,
        });
        drop(policy.step(&state, refused, at));
    }
    assert_eq!(policy.edge.route(), Some(Route::Uplink));
    assert!(policy.mic_recording());

    drop(policy.step(&state, empty(), at));
    assert!(!policy.mic_recording());
    assert_eq!(policy.edge.route(), None);
}

#[test]
fn the_buds_leaving_keep_a_span_on_its_held_list_until_the_list_empties() {
    let (mut policy, mut state) = resumed(CALL, Route::Uplink);
    state.ear = EarReport::default();
    drop(policy.step(&state, Fact::Changed, DECIDED_AT));
    assert!(policy.mic_recording());
    assert_eq!(policy.edge.route(), Some(Route::Uplink));

    drop(policy.step(&state, empty(), DECIDED_AT));
    assert!(!policy.mic_recording());
    assert_eq!(policy.edge.route(), None);
}
