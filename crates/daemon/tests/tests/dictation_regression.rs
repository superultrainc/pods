//! Opening and tail audio captured from the live dictation source.

use std::io::{self, Write};

use pods_proto::doap::doap_mode_on;
use pods_pwrig::Recorder;

use super::super::super::support::recording::{dictation_marks, frames, rms_dbfs, span_of};
use super::*;

fn mode_set_at(fixture: &Fixture) -> Instant {
    let setting = doap_mode_on();
    wait_for("DoAP mode on", || {
        fixture
            .device
            .pods
            .heard()
            .into_iter()
            .find_map(|heard| (heard.sdu == setting).then_some(heard.at))
    })
}

/// Sleeps until `at` after `mode`, and fails when the test thread got there too late for the case to run as written.
fn pause_until(mode: Instant, at: Duration) {
    const SCHEDULE_SLACK: Duration = Duration::from_millis(5);
    pause(at.saturating_sub(mode.elapsed()));
    let late = mode.elapsed().saturating_sub(at);
    assert!(
        late <= SCHEDULE_SLACK,
        "test thread reached its {at:?} step {late:?} late, so the case did not run"
    );
}

/// Bounds the minimum file lag in a window, accounting for the time between file-length observations; no upper bound when no read finished inside it.
fn least_lag(
    recorder: &Recorder<'_>,
    from: (Instant, u64),
    mode: Instant,
    window: std::ops::Range<Duration>,
) -> (Duration, Option<Duration>) {
    const POLL: Duration = Duration::from_millis(1);
    let mut lower = Duration::MAX;
    let mut upper: Option<Duration> = None;
    let mut previous = window
        .start
        .saturating_sub(from.0.saturating_duration_since(mode));
    loop {
        let started = Instant::now();
        let written = recorder.frames_on_disk().saturating_sub(from.1);
        let finished = Instant::now();
        let audio = span_of(usize::try_from(written).unwrap());
        // The extra 20 ms offsets a write just after `from` and cancels in differences between unclipped bounds.
        lower = lower.min(previous.saturating_add(FRAME).saturating_sub(audio));
        let at = finished.saturating_duration_since(mode);
        if at <= window.end {
            let wall = finished
                .saturating_duration_since(from.0)
                .saturating_add(FRAME);
            let lag = wall.saturating_sub(audio);
            upper = Some(upper.map_or(lag, |least| least.min(lag)));
        }
        if started.saturating_duration_since(mode) >= window.end {
            return (lower, upper);
        }
        previous = started.saturating_duration_since(from.0);
        if at < window.end {
            pause(POLL);
        }
    }
}

#[test]
#[expect(
    clippy::print_stderr,
    reason = "nextest captures the evidence for the retry"
)]
fn stalled_reader_keeps_the_quiet_opening_word() {
    const MAX_ATTEMPTS: usize = 2;
    for attempt in 1..=MAX_ATTEMPTS {
        let Some(detail) = stalled_reader_rig_miss() else {
            return;
        };
        assert!(attempt < MAX_ATTEMPTS, "attempt {attempt}: {detail}");
        eprintln!("attempt {attempt}: {detail}; retrying on a fresh fixture");
    }
}

/// Runs the case once, and gives the rig miss instead of a verdict when the graph paused after the quiet onset could reach the reader.
fn stalled_reader_rig_miss() -> Option<String> {
    const LEADING: u32 = 10;
    const QUIET: u32 = 2;
    const BURST: u32 = 2;
    const RELEASE: Duration = Duration::from_millis(221);
    const PAUSE_AT: Duration = Duration::from_millis(279);
    const STALL: Duration = Duration::from_millis(120);
    const PLAY_WORD: Duration = Duration::from_millis(350);
    const CHECK_QUIET: Duration = FRAME;
    const MARK_GUARD: Duration = Duration::from_millis(5);
    const MIN_QUIET_DBFS: f64 = -37.5;

    let fixture = Fixture::with_recorder_quantum();
    let doap = fixture.device.pods.doap();
    doap.hold_start(true);
    doap.burst(BURST, BURST);
    doap.silent(LEADING);
    doap.quiet(QUIET);
    doap.mark(MARK_FRAMES);
    fixture.list(CAPTURE);
    let recorder = fixture.capture();
    let mode = mode_set_at(&fixture);
    fixture.start(1);
    let mut paused_late = None;
    fixture.server.while_driver_paused(
        || {
            pause_until(mode, RELEASE);
            doap.release_start();
            // The first steady frame places the opening at 240 ms, before the graph stalls at the quiet onset.
            pause_until(mode, PAUSE_AT);
        },
        || {
            let paused_at = mode.elapsed();
            if paused_at > PAUSE_AT.saturating_add(FRAME) {
                paused_late = Some(paused_at);
                return;
            }
            // Allow the graph's last in-flight cycle to reach the recorder before checking the stall.
            pause(FRAME);
            let frames = recorder.frames_on_disk();
            pause(STALL.saturating_sub(FRAME));
            assert_eq!(
                recorder.frames_on_disk(),
                frames,
                "PipeWire driver did not pause"
            );
        },
    );
    let resumed_from = recorder.frames_on_disk();
    pause(PLAY_WORD);
    // pw-cli exits 0 on a driver command it rejects, so the resume is checked on the recorder.
    assert!(
        recorder.frames_on_disk() > resumed_from,
        "PipeWire driver did not resume"
    );

    let samples = recorder.finish();
    fixture.stopped(1);
    fixture.no_uplink();
    if let Some(paused_at) = paused_late {
        fixture.finish();
        return Some(format!(
            "the rig missed its timing, so this run cannot judge the daemon: the PipeWire pause finished at {paused_at:?}, after the quiet onset could reach the reader"
        ));
    }
    let marks = dictation_marks(&samples);
    let Some(mark) = marks.iter().max_by_key(|mark| mark.len()) else {
        panic!("no opening word recorded");
    };
    let Some(quiet_end) = mark.start.checked_sub(frames(MARK_GUARD)) else {
        panic!("the opening word began inside its guard, {marks:?}");
    };
    let Some(quiet_start) = quiet_end.checked_sub(frames(CHECK_QUIET)) else {
        panic!("the opening word began before the quiet frame, {marks:?}");
    };
    let quiet = &samples[quiet_start..quiet_end];
    let level = rms_dbfs(
        quiet
            .iter()
            .map(|&sample| f64::from(sample) / f64::from(i16::MAX)),
    );
    writeln!(
        io::stderr(),
        "quiet opening at {level:.1} dBFS, marks {marks:?}"
    )
    .unwrap();
    assert!(
        level >= MIN_QUIET_DBFS,
        "stalled reader lost the quiet opening word ({level:.1} dBFS)"
    );
    assert_marks(&samples, 1, MARK_LENGTH, (0, None));
    fixture.finish();
    None
}

#[test]
#[expect(
    clippy::print_stderr,
    reason = "nextest captures the evidence for the retry"
)]
fn late_anchor_keeps_the_last_word_at_the_tail_deadline() {
    // A 4 vCPU runner missed the rig twice in a row, 62 ms and then 14 ms behind.
    const MAX_ATTEMPTS: usize = 3;
    for attempt in 1..=MAX_ATTEMPTS {
        let Some(detail) = late_anchor_rig_miss() else {
            return;
        };
        assert!(attempt < MAX_ATTEMPTS, "attempt {attempt}: {detail}");
        eprintln!("attempt {attempt}: {detail}; retrying on a fresh fixture");
    }
}

/// Runs the case once, and gives the rig miss instead of a verdict when the recorder fell behind between the words.
fn late_anchor_rig_miss() -> Option<String> {
    const BURST: u32 = 3;
    const PER_NOTIFICATION: u32 = 2;
    const LEADING: u32 = 13;
    const FIRST_WORD: u32 = 2;
    const RELEASE: Duration = Duration::from_millis(317);
    const STALL: Duration = Duration::from_millis(67);
    const MARK_AT: Duration = Duration::from_millis(1_510);
    const PLAY_WORD: Duration = Duration::from_millis(240);
    const TAIL_DEADLINE: Duration = Duration::from_millis(1_277);
    // Ruling A closes at most 43 ms in 1 s at 1.045, so the 1,300 ms input keeps 1,252 ms after 5 ms of analysis slack.
    const TAIL_FLOOR: Duration = Duration::from_millis(1_252);
    // Watch three recorder cycles to sample near a write.
    const LAG_WINDOW: Duration = FRAME.saturating_mul(3);
    // Allow 5 ms of measured lag growth between the windows.
    const RECORDER_SLACK: Duration = Duration::from_millis(5);

    let mut fixture = Fixture::with_recorder_quantum();
    let doap = fixture.device.pods.doap();
    doap.hold_start(true);
    doap.burst(BURST, PER_NOTIFICATION);
    doap.silent(LEADING);
    doap.mark(FIRST_WORD);
    // The 2+1 burst sets the initial anchor late and fits inside the reader's normal latency.
    doap.stall(STALL);
    fixture.list(CAPTURE);
    let recorder = fixture.capture();
    let mode = mode_set_at(&fixture);
    fixture.start(1);
    pause_until(mode, RELEASE);
    doap.release_start();
    let from = (Instant::now(), recorder.frames_on_disk());
    let before = least_lag(
        &recorder,
        from,
        mode,
        RELEASE..RELEASE.saturating_add(LAG_WINDOW),
    );
    pause_until(mode, MARK_AT);
    doap.mark(MARK_FRAMES);
    let after_end = MARK_AT.saturating_add(PLAY_WORD);
    let after_start = after_end.saturating_sub(LAG_WINDOW);
    pause(after_start.saturating_sub(mode.elapsed()));
    let after = least_lag(&recorder, from, mode, after_start..after_end);
    let fell = before.1.map(|most| after.0.saturating_sub(most));
    let samples = recorder.finish();
    fixture.stopped(1);
    fixture.no_uplink();
    assert_eq!(opening(&mut fixture), (0, None), "opening catch-up ran");
    if let Some(fell) = fell.filter(|fell| *fell > RECORDER_SLACK) {
        fixture.finish();
        return Some(format!(
            "the rig missed its timing, so this run cannot judge the daemon: the recorder fell {fell:?} behind the wall clock between the words"
        ));
    }
    let unsure = before
        .1
        .and(after.1)
        .map(|most| most.saturating_sub(before.0));
    if unsure.is_none_or(|unsure| unsure > RECORDER_SLACK) {
        fixture.finish();
        panic!(
            "the test thread could not resolve recorder lag within {RECORDER_SLACK:?}, so the case did not run"
        );
    }
    let marks = dictation_marks(&samples);
    assert_eq!(marks.len(), 2, "{marks:?}");
    assert_marks(
        &samples[..marks[0].end],
        1,
        FRAME.saturating_mul(FIRST_WORD),
        (0, None),
    );
    assert_marks(&samples[marks[0].end..], 1, MARK_LENGTH, (0, None));
    // The words span 1,300 ms in the input, or less on the recorder clock once the reader catches up.
    let Some(span) = marks[1].end.checked_sub(marks[0].start) else {
        panic!("the last word ended before the first began, {marks:?}");
    };
    let tail = span_of(span);
    writeln!(io::stderr(), "tail ends at {tail:?}, marks {marks:?}").unwrap();
    assert!(
        tail <= TAIL_DEADLINE,
        "late anchor lost the last word at {TAIL_DEADLINE:?}, it ended at {tail:?}, {marks:?}"
    );
    assert!(
        tail >= TAIL_FLOOR,
        "catch-up dropped audio between the words, the tail ended at {tail:?}, {marks:?}"
    );
    fixture.finish();
    None
}
