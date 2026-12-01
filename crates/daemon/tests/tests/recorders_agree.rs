//! When two recordings of the daemon's node are one hearing, by the samples alone.

use std::f64::consts::TAU;

use pods_samples::opus::MARK_HZ;

use super::super::support::recording::{
    CaptureError, Counts, GraphDelivery, RECORDER_RATE, judge_capture, recorders_disagree,
    retry_rig_miss, span_of,
};

/// The silence before the first word, on a whole 2.5 ms analysis window of the capture's grid.
const LEAD: usize = 1_000;
/// Three 20 ms frames of the mark at 16 kHz.
const WORD: usize = 960;
/// The silence between the words, so the last starts at 10,020, half a window into one of the capture's windows.
const BETWEEN: usize = 8_060;
const TAIL: usize = 1_600;
/// Half an analysis window, so the witness's grid falls half a window off the capture's.
const HALF_WINDOW: usize = 20;
/// One 20 ms graph cycle at 16 kHz.
const CYCLE: usize = 320;
/// Far over the mark floor, which is about 1,300 at the fake's level.
const MARK_AMPLITUDE: f64 = 8_000.0;

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a sine inside full scale, rounded to a sample value"
)]
fn mark(samples: usize) -> Vec<i16> {
    let step = TAU * f64::from(MARK_HZ) / f64::from(RECORDER_RATE);
    (0..samples)
        .map(|at| (MARK_AMPLITUDE * (step * f64::from(u32::try_from(at).unwrap())).sin()) as i16)
        .collect()
}

/// Two words `between` samples apart as the daemon's node gives them, from the capture's first sample.
fn words(between: usize) -> Vec<i16> {
    [
        vec![0; LEAD],
        mark(WORD),
        vec![0; between],
        mark(WORD),
        vec![0; TAIL],
    ]
    .concat()
}

fn heard() -> Vec<i16> {
    words(BETWEEN)
}

/// The same hearing in a witness that began half a window before the capture.
fn witnessed(heard: &[i16]) -> Vec<i16> {
    [&[0; HALF_WINDOW][..], heard].concat()
}

#[test]
fn one_hearing_agrees() {
    let heard = heard();
    assert_eq!(recorders_disagree(&heard, &witnessed(&heard)), None);
}

#[test]
fn a_stop_inside_the_last_word_cuts_both_alike() {
    const CUT: usize = 10_500;
    let heard = heard();
    assert_eq!(recorders_disagree(&heard[..CUT], &witnessed(&heard)), None);
}

#[test]
fn a_gap_inside_a_word_that_one_grid_sees_is_no_rig_miss() {
    // One whole window of the capture's grid, which is half of each of two windows on the witness's.
    const GAP: std::ops::Range<usize> = 1_120..1_160;
    let mut heard = heard();
    heard[GAP].fill(0);
    assert_eq!(recorders_disagree(&heard, &witnessed(&heard)), None);
}

#[test]
fn a_word_starting_at_the_stop_is_no_rig_miss() {
    // The capture keeps 40 samples of the last word: one window of its grid counts, none of the witness's ends inside the span.
    const CUT: usize = 10_060;
    let heard = heard();
    assert_eq!(recorders_disagree(&heard[..CUT], &witnessed(&heard)), None);
}

#[test]
fn every_stop_across_the_last_word_agrees() {
    // From a window before the last word to one past its end, so every phase of both grids meets the cut.
    const CUTS: std::ops::RangeInclusive<usize> = 9_980..=11_020;
    let heard = heard();
    let witnessed = witnessed(&heard);
    for cut in CUTS {
        let detail = recorders_disagree(&heard[..cut], &witnessed);
        assert_eq!(detail, None, "a capture stopped at {cut}");
        // A capture that began first leaves the witness's grid the later end, so the witness may hold the mark more.
        let early = &witnessed[..cut.saturating_add(HALF_WINDOW)];
        let detail = recorders_disagree(early, &heard);
        assert_eq!(detail, None, "a capture that began first stopped at {cut}");
    }
}

#[test]
fn a_late_word_with_stops_a_cycle_apart_is_judged() {
    // The words then span 21,480 samples, 1.3425 s, past the 1.277 s tail deadline the capture is judged by.
    const LATE: usize = 19_560;
    let heard = words(LATE);
    let end = heard.len().saturating_sub(TAIL);
    let early = end.saturating_sub(CYCLE);
    let detail = recorders_disagree(&heard[..end], &witnessed(&heard[..early]));
    assert_eq!(detail, None, "the witness stopped a cycle early");
    let detail = recorders_disagree(&heard[..early], &witnessed(&heard[..end]));
    assert_eq!(detail, None, "the capture stopped a cycle early");
}

#[test]
fn a_cycle_the_capture_lost_is_a_rig_miss() {
    let lost = words(BETWEEN.saturating_sub(CYCLE));
    assert!(recorders_disagree(&lost, &witnessed(&heard())).is_some());
}

#[test]
#[should_panic(expected = "attempt 1: both recorders failed")]
fn a_cut_both_recorders_heard_fails_on_the_first_attempt() {
    let mut cut = heard();
    cut[LEAD.saturating_add(WORD).saturating_sub(CYCLE)..LEAD.saturating_add(WORD)].fill(0);
    let witness = witnessed(&cut);
    let mut ran = false;
    retry_rig_miss(|| {
        assert!(
            !std::mem::replace(&mut ran, true),
            "a shared cut was retried"
        );
        judge_capture(
            &cut,
            &witness,
            &[span_of(WORD); 2],
            GraphDelivery::FULL,
            Counts::default(),
            "",
        )
        .err()
    });
}

#[test]
fn a_route_timeout_in_the_daemon_log_is_a_rig_miss() {
    let heard = heard();
    let witness = witnessed(&heard);
    let log = "mic: recorder linked\nmic: route unknown after 101 ms, dictation\n";
    let result = judge_capture(
        &heard,
        &witness,
        &[span_of(WORD); 2],
        GraphDelivery::FULL,
        Counts::default(),
        log,
    );
    assert!(
        matches!(result, Err(CaptureError::RigMiss(ref detail)) if detail.contains("setup race")),
        "{result:?}"
    );
}

#[test]
fn a_starved_graph_never_passes_and_never_blames_the_daemon() {
    const STARVED: GraphDelivery = GraphDelivery {
        capture: (950, 1_000),
        witness: (950, 1_000),
    };
    let intact = heard();
    let result = judge_capture(
        &intact,
        &witnessed(&intact),
        &[span_of(WORD); 2],
        STARVED,
        Counts::default(),
        "",
    );
    assert!(
        matches!(result, Err(CaptureError::RigMiss(ref detail)) if detail.contains("graph starved")),
        "starved intact run: {result:?}"
    );

    let mut cut = intact;
    cut[LEAD.saturating_add(WORD).saturating_sub(CYCLE)..LEAD.saturating_add(WORD)].fill(0);
    let result = judge_capture(
        &cut,
        &witnessed(&cut),
        &[span_of(WORD); 2],
        STARVED,
        Counts::default(),
        "",
    );
    assert!(
        matches!(result, Err(CaptureError::RigMiss(ref detail)) if detail.contains("graph starved")),
        "starved cut run: {result:?}"
    );
}

#[test]
#[should_panic(expected = "attempt 2: the case did not run: graph starved")]
fn two_starved_attempts_fail_as_did_not_run() {
    const STARVED: GraphDelivery = GraphDelivery {
        capture: (950, 1_000),
        witness: (950, 1_000),
    };
    let heard = heard();
    let witness = witnessed(&heard);
    retry_rig_miss(|| {
        judge_capture(
            &heard,
            &witness,
            &[span_of(WORD); 2],
            STARVED,
            Counts::default(),
            "",
        )
        .err()
    });
}

#[test]
fn a_one_quantum_shared_gap_with_zero_counters_is_a_rig_miss() {
    const SPLIT_OFFSET: usize = 300;
    const QUANTUM_SAMPLES: [usize; 2] = [170, 171];
    for hole in QUANTUM_SAMPLES {
        let mut split = heard();
        let start = LEAD.saturating_add(SPLIT_OFFSET);
        split[start..start.saturating_add(hole)].fill(0);
        let result = judge_capture(
            &split,
            &witnessed(&split),
            &[span_of(WORD); 2],
            GraphDelivery::FULL,
            Counts::default(),
            "",
        );
        assert!(
            matches!(
                result,
                Err(CaptureError::RigMiss(ref detail)) if detail.contains("one-quantum shared graph gap")
            ),
            "hole {hole}: {result:?}"
        );
    }
}

#[test]
#[should_panic(expected = "attempt 1: both recorders failed")]
fn a_one_quantum_shared_gap_with_nonzero_counter_fails_on_attempt_one() {
    const SPLIT_OFFSET: usize = 300;
    const QUANTUM_SAMPLE: usize = 170;
    let mut split = heard();
    let start = LEAD.saturating_add(SPLIT_OFFSET);
    split[start..start.saturating_add(QUANTUM_SAMPLE)].fill(0);
    let witness = witnessed(&split);
    let mut ran = false;
    retry_rig_miss(|| {
        assert!(
            !std::mem::replace(&mut ran, true),
            "a nonzero-counter gap was retried"
        );
        judge_capture(
            &split,
            &witness,
            &[span_of(WORD); 2],
            GraphDelivery::FULL,
            Counts {
                underruns: 1,
                ..Counts::default()
            },
            "",
        )
        .err()
    });
}

#[test]
#[should_panic(expected = "attempt 1: both recorders failed")]
fn a_twenty_ms_shared_gap_with_zero_counters_fails_on_attempt_one() {
    const SPLIT_OFFSET: usize = 300;
    let mut split = heard();
    let start = LEAD.saturating_add(SPLIT_OFFSET);
    split[start..start.saturating_add(CYCLE)].fill(0);
    let witness = witnessed(&split);
    let mut ran = false;
    retry_rig_miss(|| {
        assert!(
            !std::mem::replace(&mut ran, true),
            "a 20 ms shared gap was retried"
        );
        judge_capture(
            &split,
            &witness,
            &[span_of(WORD); 2],
            GraphDelivery::FULL,
            Counts::default(),
            "",
        )
        .err()
    });
}
