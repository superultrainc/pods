//! A span decided on the recorder list held across a pause of the source ends when that list empties, through the daemon.

use std::path::Path;

use super::*;

use super::super::support::dictation::LEFT;
use super::super::support::recording::LEFT as SOURCE_LEFT;
use super::super::support::uplink::wait_mic;

const PLAYBACK_SPAN: Duration = Duration::from_secs(30);
const GRAPH_RUNNING: Duration = Duration::from_millis(100);

/// How many lines of the daemon's log start with `start`.
fn logged(log: &Path, start: &str) -> usize {
    let log = fs::read_to_string(log).unwrap();
    log.lines().filter(|line| line.starts_with(start)).count()
}

#[test]
fn the_list_emptying_stops_a_dictation_on_its_held_list() {
    let mut fixture = Fixture::new();
    let log = fixture.rig.daemon().log.clone();
    let mut playback = pace(&fixture.rig, &fixture.server, PLAYBACK_SPAN);
    ready_to_read(&playback.recorder, GRAPH_RUNNING);
    let listed = fixture.list(CAPTURE);
    let recorder = fixture.capture();
    fixture.streaming(1);
    drop(recorder.finish());
    fixture.stopped(1);

    // The stream stays listed while the source pauses, so no list comes for the second span.
    let recorder = fixture.capture();
    fixture.streaming(2);
    assert_eq!(logged(&log, "mic: recorders (dictation 1, other 0)"), 1);

    // Keep the source Streaming through a graph link outside the fake audio server's recorder list.
    fixture.server.link(&node_name(), playback.recorder.node());
    drop(recorder.finish());
    assert_eq!(wait_node(&fixture.server)["info"]["state"], "running");
    fixture.audio.remove_recorder(listed);
    fixture.rig.wait_logged(NO_RECORDER);
    fixture.stopped(2);
    assert_eq!(logged(&log, LEFT), 2);
    assert_eq!(logged(&log, SOURCE_LEFT), 2);
    assert_eq!(wait_node(&fixture.server)["info"]["state"], "running");
    assert!(playback.player.wait(Duration::ZERO).is_none());
    assert_no_sink_call(&fixture.rig, &fixture.audio);
    drop(playback);
    fixture.no_uplink();
    fixture.finish();
}

#[test]
fn the_list_emptying_ends_a_call_on_its_held_list() {
    const ROUTE: &str = "mic: route uplink (1 recorders)";
    let mut fixture = Fixture::new();
    let log = fixture.rig.daemon().log.clone();
    let mut playback = pace(&fixture.rig, &fixture.server, PLAYBACK_SPAN);
    ready_to_read(&playback.recorder, GRAPH_RUNNING);
    let listed = fixture.list(Listed::Program);
    let call = fixture.call();
    uplink(&fixture);
    drop(call.finish());
    wait_mic(&fixture.rig, "live");

    // The stream stays listed while the source pauses, so the route waits out its deadline.
    let call = fixture.call();
    wait_for("the second recording's route", || {
        (logged(&log, ROUTE) == 2).then_some(())
    });
    wait_mic(&fixture.rig, "recording");
    assert_eq!(logged(&log, "mic: recorders (dictation 0, other 1)"), 1);

    // Keep the source Streaming through a graph link outside the fake audio server's recorder list.
    fixture.server.link(&node_name(), playback.recorder.node());
    drop(call.finish());
    assert_eq!(wait_node(&fixture.server)["info"]["state"], "running");
    fixture.audio.remove_recorder(listed);
    fixture.rig.wait_logged(NO_RECORDER);
    wait_mic(&fixture.rig, "live");
    assert_eq!(logged(&log, SOURCE_LEFT), 2);
    assert_eq!(wait_node(&fixture.server)["info"]["state"], "running");
    assert!(playback.player.wait(Duration::ZERO).is_none());
    assert_eq!(fixture.device.pods.doap().starts(), 0);
    drop(playback);
    fixture.finish();
}
