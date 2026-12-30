//! Dictation mode and Conversation Awareness through the daemon binary.

#[expect(dead_code, reason = "each suite uses part of the shared support")]
mod support;

use std::time::Duration;

use pods_core::policy::dictation::MODE_SETTLE_MS;
use pods_proto::doap::{doap_mode_off, doap_mode_on};

use support::dictation::{CAPTURE, Fixture};
use support::{HANG_LIMIT, pause};

#[test]
fn aborted_40ms_dictation_holds_mode_off_for_90ms() {
    const ABORT_AFTER: Duration = Duration::from_millis(40);
    let fixture = Fixture::new();
    let listed = fixture.list(CAPTURE);
    let recorder = fixture.capture();
    let pods = &fixture.device.pods;
    let on = pods.wait_heard(&doap_mode_on(), 1, HANG_LIMIT).unwrap()[0].at;

    pause(ABORT_AFTER.saturating_sub(on.elapsed()));
    fixture.audio.remove_recorder(listed);
    drop(recorder.finish());

    let off = pods.wait_heard(&doap_mode_off(), 1, HANG_LIMIT).unwrap()[0].at;
    let held = off.duration_since(on);
    assert!(
        held >= Duration::from_millis(MODE_SETTLE_MS),
        "ModeOff followed Mode by {held:?}"
    );
    assert_eq!(pods.doap().starts(), 0);
    fixture.no_uplink();
    fixture.finish();
}
