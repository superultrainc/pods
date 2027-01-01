//! Temporary Conversation Awareness changes when another pair takes the link of the same daemon.

use std::mem;
use std::sync::Arc;

use pods_fake::doap::Table;
use pods_trap::Answer;

use super::*;
use crate::support::audio::PERCENT;
use crate::support::audio::protocol::SinkState;
use crate::support::audio::wire::sink_named;
use crate::support::pipewire::{record, wait_no_node};

/// Longer than the settle after `ModeOff` and than the one second a reconnect waits for a report.
pub(super) const NO_CA_WRITE_WAIT: Duration = Duration::from_millis(1_100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OffReport {
    Late,
    Absent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Teardown,
    Sigkill,
}

/// Pair A reported CA on and left, and pair B with its CA at `value` is ready in its place.
fn second_pair(value: u8, answer: impl FnOnce(&Device) -> Option<Answer>) -> Fixture {
    let mut fixture = refusing_fixture();
    let second = fixture.rig.add_pods(Profile::default());
    second.pods.doap().table(Table::Observed);
    second.pods.refuse_while_ca_on(true);
    second.pods.set_setting(CONVERSATION_AWARENESS, value);
    fixture.rig.disconnect();
    wait_no_node(&fixture.server);
    let sink = sink_named(second.address);
    fixture.audio.add_sink(&sink, PERCENT);
    fixture.audio.set_default_sink(&sink);
    fixture.audio.set_sink_state(&sink, SinkState::Running);
    if let Some(answer) = answer(&second) {
        fixture.rig.answer(&second, answer);
    }
    drop(mem::replace(&mut fixture.device, second));
    fixture.rig.link_up(&fixture.device);
    wait_ready(&fixture);
    assert!(!restore_file(&fixture).exists());
    fixture
}

fn wait_ready(fixture: &Fixture) {
    fixture.rig.wait_filled();
    fixture.rig.wait_sink_told();
    wait_node(&fixture.server);
    support::dictation::status(&fixture.rig, "armed");
    wait_mic(&fixture.rig, "ready");
}

pub(super) fn count_heard(fixture: &Fixture, packet: &[u8]) -> usize {
    let heard = fixture.device.pods.heard();
    heard.iter().filter(|heard| heard.sdu == packet).count()
}

/// One dictation refused with CA on, recovered on `DoAP` and restored; `nth` counts them on this pair. Gives the moment before its recorder left, which its restore cannot precede.
pub(super) fn recovers_and_restores(fixture: &Fixture, nth: usize, starts: u32) -> Instant {
    let listed = fixture.list(CAPTURE);
    let recorder = record(&fixture.rig, &fixture.server, "recovered.wav");
    fixture.streaming(starts);
    assert_owed(fixture);
    let leaving = Instant::now();
    fixture.audio.remove_recorder(listed);
    drop(recorder.finish());
    heard(fixture, &ca(CA_ON), nth);
    wait_cleared(fixture);
    support::dictation::status(&fixture.rig, "armed");
    assert_eq!(count_heard(fixture, &ca(CA_OFF)), nth);
    let state = fixture.rig.status();
    assert_eq!(state["conversational_awareness"], true);
    assert_eq!(state["ca_changes_total"], 0);
    leaving
}

fn an_unknown_ca_is_never_written(report: OffReport, end: End) {
    let mut fixture = second_pair(CA_OFF, |_| None);
    let doap = fixture.device.pods.doap();
    doap.refuse_starts(1);
    let listed = fixture.list(CAPTURE);
    let recorder = record(&fixture.rig, &fixture.server, "first.wav");
    if report == OffReport::Late {
        wait_for("the refused START", || (doap.starts() >= 1).then_some(()));
        fixture
            .device
            .pods
            .set_setting(CONVERSATION_AWARENESS, CA_OFF);
    }
    fixture.streaming(2);
    let owed_on_disk = restore_file(&fixture).exists();
    if end == End::Sigkill {
        kill_process(fixture.rig.daemon().pid(), Signal::KILL).unwrap();
        assert!(!fixture.rig.exited(HANG_LIMIT).success());
    }
    fixture.audio.remove_recorder(listed);
    drop(recorder.finish());
    if end == End::Sigkill {
        fixture.rig.link_down(&fixture.device);
        fixture.rig.start();
        fixture.rig.link_up(&fixture.device);
        fixture.rig.wait_filled();
        if report == OffReport::Late {
            fixture
                .device
                .pods
                .set_setting(CONVERSATION_AWARENESS, CA_OFF);
        }
    } else {
        fixture.stopped(1);
    }
    pause(NO_CA_WRITE_WAIT);
    let writes = [CA_OFF, CA_ON].map(|value| count_heard(&fixture, &ca(value)));
    assert_eq!(
        (owed_on_disk, writes),
        (false, [0, 0]),
        "(record for B, [off, on] writes to B) with the off report {report:?} and {end:?}"
    );
    assert!(!restore_file(&fixture).exists());
    let state = fixture.rig.status();
    assert_eq!(state["ca_changes_total"], 0);
    // With no report from B, the status keeps showing what the last pair reported until a restart.
    let shown = report == OffReport::Absent && end == End::Teardown;
    assert_eq!(state["conversational_awareness"], shown);

    wait_ready(&fixture);
    let listed = fixture.list(CAPTURE);
    let recorder = record(&fixture.rig, &fixture.server, "second.wav");
    fixture.streaming(3);
    fixture.audio.remove_recorder(listed);
    drop(recorder.finish());
    support::dictation::status(&fixture.rig, "armed");
    assert_eq!(doap.starts(), 3, "the second recording took one START");
    fixture.no_uplink();
    fixture.finish();
}

#[test]
fn a_late_off_report_never_switches_the_second_pair() {
    an_unknown_ca_is_never_written(OffReport::Late, End::Teardown);
}

#[test]
fn a_missing_report_never_switches_the_second_pair() {
    an_unknown_ca_is_never_written(OffReport::Absent, End::Teardown);
}

#[test]
fn a_late_off_report_leaves_no_restore_after_a_sigkill() {
    an_unknown_ca_is_never_written(OffReport::Late, End::Sigkill);
}

#[test]
fn a_missing_report_leaves_no_restore_after_a_sigkill() {
    an_unknown_ca_is_never_written(OffReport::Absent, End::Sigkill);
}

#[test]
fn a_second_pair_that_reports_on_is_suspended_and_restored() {
    let fixture = second_pair(CA_ON, |_| None);
    fixture
        .device
        .pods
        .set_setting(CONVERSATION_AWARENESS, CA_ON);
    support::uplink::read_up_to_now(&fixture.rig, &fixture.device);
    recovers_and_restores(&fixture, 1, 2);
    recovers_and_restores(&fixture, 2, 4);
    fixture.no_uplink();
    fixture.finish();
}

#[test]
fn a_second_pair_that_reports_on_before_the_link_is_up_is_suspended_and_restored() {
    let fixture = second_pair(CA_ON, |second| {
        let pods = second.pods.clone();
        Some(Answer::Accept {
            after: Duration::ZERO,
            serve: Arc::new(move |channel| {
                // Sent before the pods can answer the handshake, so it is read before the link is up.
                channel.try_send(&ca(CA_ON)).unwrap();
                pods.serve(channel);
            }),
        })
    });
    recovers_and_restores(&fixture, 1, 2);
    fixture.no_uplink();
    fixture.finish();
}

#[test]
fn a_reconnect_restore_lets_the_same_link_suspend_ca_again() {
    let fixture = refusing_fixture();
    let listed = fixture.list(CAPTURE);
    let recorder = record(&fixture.rig, &fixture.server, "dropped.wav");
    fixture.streaming(2);
    fixture.rig.close_channel(&fixture.device);
    assert_owed(&fixture);
    fixture.audio.remove_recorder(listed);
    drop(recorder.finish());

    // The pods report no CA on this link, so only the restore itself tells the daemon it is on.
    fixture.rig.accept(&fixture.device);
    heard(&fixture, &ca(CA_ON), 1);
    wait_cleared(&fixture);
    wait_ready(&fixture);
    recovers_and_restores(&fixture, 2, 4);
    fixture.no_uplink();
    fixture.finish();
}
