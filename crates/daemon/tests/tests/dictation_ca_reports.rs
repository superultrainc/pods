//! Conversation Awareness off reports that arrive right after a dictation gave awareness back.

use pods_core::link::REPORT_HOLD_MS;

use super::dictation_ca_pairs::{NO_CA_WRITE_WAIT, count_heard, recovers_and_restores};
use super::*;
use crate::support::pipewire::record;
use crate::support::uplink::read_up_to_now;

const REPORT_HOLD: Duration = Duration::from_millis(REPORT_HOLD_MS);

#[test]
fn a_delayed_off_echo_after_the_restore_does_not_stop_the_next_recovery() {
    let fixture = refusing_fixture();
    recovers_and_restores(&fixture, 1, 2);
    let restored = heard(&fixture, &ca(CA_ON), 1);
    // Only the packet, as a late echo of the temporary write: the pods themselves keep CA on.
    fixture.device.pods.send(&ca(CA_OFF));
    read_up_to_now(&fixture.rig, &fixture.device);
    recovers_and_restores(&fixture, 2, 4);
    let suspended = heard(&fixture, &ca(CA_OFF), 2);
    assert!(
        suspended.duration_since(restored) < REPORT_HOLD,
        "the second dictation began after the hold, so it proves nothing"
    );
    fixture.no_uplink();
    fixture.finish();
}

#[test]
fn an_off_report_that_outlasts_the_hold_is_shown_and_ends_the_suspensions() {
    let fixture = refusing_fixture();
    let leaving = recovers_and_restores(&fixture, 1, 2);
    fixture
        .device
        .pods
        .set_setting(CONVERSATION_AWARENESS, CA_OFF);
    fixture
        .rig
        .wait_status("CA off once the hold passed", |state| {
            state["conversational_awareness"] == false
        });
    // This is a causal floor; ca_timing checks the exact report deadline.
    let elapsed = leaving.elapsed();
    assert!(
        elapsed >= MODE_SETTLE.saturating_add(REPORT_HOLD),
        "the settle and report hold together took {elapsed:?}"
    );

    fixture.device.pods.doap().refuse_starts(1);
    let listed = fixture.list(CAPTURE);
    let recorder = record(&fixture.rig, &fixture.server, "after.wav");
    fixture.streaming(4);
    fixture.audio.remove_recorder(listed);
    drop(recorder.finish());
    support::dictation::status(&fixture.rig, "armed");
    pause(NO_CA_WRITE_WAIT);
    let writes = [CA_OFF, CA_ON].map(|value| count_heard(&fixture, &ca(value)));
    assert_eq!(writes, [1, 1], "[off, on] writes after CA was switched off");
    assert!(!restore_file(&fixture).exists());
    fixture.no_uplink();
    fixture.finish();
}
