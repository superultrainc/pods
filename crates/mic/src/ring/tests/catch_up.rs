use super::{
    Arc, DOAP_LATENCY_MS, Duration, NODE_LATENCY_MS, NS_PER_SECOND, PARTS_PER_MILLION, PERIOD,
    Path, QUANTUM, RATE_HZ, REALIGN_MS, Reader, Ring, SPEECH_FLOOR, STALL_RATIO_LIMIT,
    STEER_MAX_PPM, converter_request, ns_of, scaled, stopped_recording_with,
};
use crate::{NS_PER_MS, OPENING_EXIT_MS};

#[test]
fn stalled_speech_gets_at_most_one_second_of_fast_source_frames_per_stall() {
    const LATE_PERIOD: Duration = Duration::from_millis(200);
    const FAST_AUDIO: Duration = Duration::from_secs(1);
    let max_fast_frames = scaled(ns_of(FAST_AUDIO), RATE_HZ, NS_PER_SECOND);
    let drift = STEER_MAX_PPM / PARTS_PER_MILLION;
    let bound = i64::from(REALIGN_MS) * i64::from(crate::FRAMES_PER_MS);
    for (path, latency, converter) in [
        (Path::Dictation, DOAP_LATENCY_MS, false),
        (Path::Uplink, NODE_LATENCY_MS, false),
        (Path::Dictation, DOAP_LATENCY_MS, true),
        (Path::Uplink, NODE_LATENCY_MS, true),
    ] {
        let ring = Arc::new(Ring::new());
        let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
        ring.start_run(path);
        ring.publish(0);
        resync.request();
        let mut now = Duration::from_millis(u64::from(latency)) + PERIOD;
        let mut heard = [0.0; QUANTUM];
        let mut read = |now: Duration| {
            let end = scaled(ns_of(now), RATE_HZ, NS_PER_SECOND);
            ring.write((ring.end()..end).map(|_| SPEECH_FLOOR));
            let ratio = if converter {
                reader.read_for_converter(now, &mut heard, QUANTUM)
            } else {
                reader.read(now, &mut heard)
            };
            let (target, _) = ring.target(now).unwrap();
            (ratio, target - reader.next)
        };
        read(now);
        let quantum = i64::try_from(QUANTUM).unwrap();
        for stall in 1..=3 {
            now += LATE_PERIOD;
            for spent in (0..max_fast_frames).step_by(QUANTUM) {
                let (ratio, lag) = read(now);
                assert!(
                    lag > bound,
                    "{path:?}, converter {converter}, stall {stall}, lag {lag}"
                );
                assert!(
                    ratio > 1.0 + drift && ratio <= STALL_RATIO_LIMIT,
                    "{path:?}, converter {converter}, stall {stall}, ratio {ratio} after {spent} fast frames"
                );
                now += PERIOD.div_f64(ratio);
            }
            // The third stall lands while the second's last fast read is still charged, and must start a full budget.
            if stall == 2 {
                continue;
            }
            for _ in 0..max_fast_frames / quantum {
                let (ratio, lag) = read(now);
                assert!(
                    lag > bound,
                    "{path:?}, converter {converter}, stall {stall}, lag {lag}"
                );
                assert!(
                    ratio <= 1.0 + drift,
                    "{path:?}, converter {converter}, stall {stall}, ratio {ratio} after {max_fast_frames} fast frames"
                );
                now += PERIOD.div_f64(ratio);
            }
        }
    }
}

#[test]
fn an_anchor_advance_does_not_extend_an_active_stall_budget() {
    const STALL: Duration = Duration::from_millis(200);
    const SMALL_ADVANCE_MS: i64 = 2;
    let first = Duration::from_millis(u64::from(DOAP_LATENCY_MS)) + PERIOD;
    let stalled = first + STALL;
    let quantum = i64::try_from(QUANTUM).unwrap();
    for advance_ms in [SMALL_ADVANCE_MS, i64::from(REALIGN_MS) + 1] {
        let ring = Arc::new(Ring::new());
        let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
        ring.start_run(Path::Dictation);
        ring.publish(0);
        let written = scaled(ns_of(stalled + PERIOD), RATE_HZ, NS_PER_SECOND);
        ring.write((0..written).map(|_| SPEECH_FLOOR));
        let mut heard = [0.0; QUANTUM];

        resync.request();
        reader.read(first, &mut heard);
        let ratio = reader.read(stalled, &mut heard);
        assert!(ratio > 1.0 + STEER_MAX_PPM / PARTS_PER_MILLION);
        let remaining = reader.catch_up_left;
        assert!(remaining > quantum);
        assert_eq!(reader.catch_up_floor, REALIGN_MS);

        ring.publish(-advance_ms * NS_PER_MS);
        reader.read(stalled + PERIOD.div_f64(ratio), &mut heard);
        assert_eq!(
            reader.catch_up_left,
            remaining - quantum,
            "a {advance_ms} ms advance refreshed the stall budget"
        );
        assert_eq!(reader.catch_up_floor, REALIGN_MS);
    }
}

#[test]
fn an_anchor_advance_during_opening_uses_only_the_opening_rate() {
    const ADVANCE_MS: i64 = 2;
    let ring = Arc::new(Ring::new());
    let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
    let mut heard = [0.0; QUANTUM];
    resync.request();
    reader.read(Duration::ZERO, &mut heard);

    ring.start_run(Path::Dictation);
    let now = Duration::from_millis(u64::from(DOAP_LATENCY_MS)) + 5 * PERIOD;
    ring.open(now);
    ring.publish(0);
    let written = scaled(ns_of(now + PERIOD), RATE_HZ, NS_PER_SECOND);
    ring.write((0..written).map(|_| SPEECH_FLOOR));
    let ratio = reader.read(now, &mut heard);
    assert!(ratio > STALL_RATIO_LIMIT);
    assert!(reader.opening.is_some());

    ring.publish(-ADVANCE_MS * NS_PER_MS);
    let ratio = reader.read(now + PERIOD.div_f64(ratio), &mut heard);
    assert!(ratio > STALL_RATIO_LIMIT);
    assert_eq!(
        reader.catch_up_left, 0,
        "the anchor advance armed a second rate budget during opening"
    );
}

#[test]
fn an_anchor_advance_does_not_renew_a_spent_stall_budget() {
    const STALL: Duration = Duration::from_millis(200);
    const ADVANCE_MS: i64 = 2;
    const READS_AFTER: usize = 100;
    let max_fast_frames = scaled(ns_of(Duration::from_secs(1)), RATE_HZ, NS_PER_SECOND);
    let drift = STEER_MAX_PPM / PARTS_PER_MILLION;
    let bound = i64::from(REALIGN_MS) * i64::from(crate::FRAMES_PER_MS);
    let quantum = i64::try_from(QUANTUM).unwrap();
    for converter in [false, true] {
        let ring = Arc::new(Ring::new());
        let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
        ring.start_run(Path::Dictation);
        ring.publish(0);
        resync.request();
        let mut now = Duration::from_millis(u64::from(DOAP_LATENCY_MS)) + PERIOD;
        let mut heard = [0.0; QUANTUM];
        let mut read = |now: Duration| {
            let end = scaled(ns_of(now), RATE_HZ, NS_PER_SECOND);
            ring.write((ring.end()..end).map(|_| SPEECH_FLOOR));
            let ratio = if converter {
                reader.read_for_converter(now, &mut heard, QUANTUM)
            } else {
                reader.read(now, &mut heard)
            };
            let (target, _) = ring.target(now).unwrap();
            (ratio, target - reader.next)
        };
        read(now);
        now += STALL;
        let mut fast = 0;
        for _ in (0..max_fast_frames).step_by(QUANTUM) {
            let (ratio, _) = read(now);
            if ratio > 1.0 + drift {
                fast += quantum;
            }
            now += PERIOD.div_f64(ratio);
        }
        assert_eq!(fast, max_fast_frames, "converter {converter}");
        ring.publish(-ADVANCE_MS * NS_PER_MS);
        for _ in 0..READS_AFTER {
            let (ratio, lag) = read(now);
            assert!(lag > bound, "converter {converter}, lag {lag}");
            assert!(
                ratio <= 1.0 + drift,
                "converter {converter}: a {ADVANCE_MS} ms anchor advance renewed a spent stall budget at ratio {ratio}"
            );
            now += PERIOD.div_f64(ratio);
        }
    }
}

/// Reads `count` quanta of speech from `now` and gives how many asked for more than the drift ratio, and the time after them.
fn fast_reads(
    ring: &Ring,
    reader: &mut Reader,
    mut now: Duration,
    count: usize,
) -> (usize, Duration) {
    let drift = STEER_MAX_PPM / PARTS_PER_MILLION;
    let mut heard = [0.0; QUANTUM];
    let mut fast = 0_usize;
    for _ in 0..count {
        let end = scaled(ns_of(now), RATE_HZ, NS_PER_SECOND);
        ring.write((ring.end()..end).map(|_| SPEECH_FLOOR));
        let ratio = reader.read(now, &mut heard);
        if ratio > 1.0 + drift {
            fast = fast.saturating_add(1);
        }
        now = now.saturating_add(PERIOD.div_f64(ratio));
    }
    (fast, now)
}

#[test]
fn an_anchor_advance_on_a_caught_up_reader_arms_its_own_budget() {
    const ADVANCE_MS: i64 = 3;
    let ring = Arc::new(Ring::new());
    let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
    ring.start_run(Path::Dictation);
    ring.publish(0);
    resync.request();
    let first = Duration::from_millis(u64::from(DOAP_LATENCY_MS)) + PERIOD;
    let (fast, now) = fast_reads(&ring, &mut reader, first, 2);
    assert_eq!(fast, 0);
    assert!(reader.opening.is_none());
    assert_eq!(reader.catch_up_left, 0);
    assert_eq!(reader.catch_up_floor, REALIGN_MS);

    ring.publish(-ADVANCE_MS * NS_PER_MS);
    let (fast, _) = fast_reads(&ring, &mut reader, now, 1);
    assert_eq!(
        fast, 1,
        "a {ADVANCE_MS} ms anchor advance did not arm catch-up"
    );
    assert!(reader.opening.is_none());
    assert!(reader.catch_up_left > 0);
    assert_eq!(reader.catch_up_floor, OPENING_EXIT_MS);
}

#[test]
fn a_missed_cycle_at_a_512_frame_quantum_is_a_stall() {
    const SHORT_QUANTUM: usize = 683;
    const SHORT_PERIOD: Duration = Duration::from_nanos(10_671_875);
    const CONVERTER_CAPACITY: usize = 16_384;
    const WARMUP_READS: usize = 20;
    const SLIPS: usize = 4;
    const READS_BETWEEN_SLIPS: usize = 19;
    const RECOVERY_READS: usize = 94;
    let drift = STEER_MAX_PPM / PARTS_PER_MILLION;
    let bound = i64::from(REALIGN_MS) * i64::from(crate::FRAMES_PER_MS);
    let max_fast_frames = usize::try_from(RATE_HZ).unwrap();
    for converter in [true, false] {
        let ring = Arc::new(Ring::new());
        let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
        ring.start_run(Path::Dictation);
        ring.publish(0);
        resync.request();
        let mut now = Duration::from_millis(u64::from(DOAP_LATENCY_MS)) + SHORT_PERIOD;
        let mut heard = [0.0; 2 * SHORT_QUANTUM];
        let (mut ratio, mut fraction) = (1.0, 0.0);
        let mut step = |now: Duration| {
            let end = scaled(ns_of(now), RATE_HZ, NS_PER_SECOND);
            ring.write((ring.end()..end).map(|_| SPEECH_FLOOR));
            let fast = if converter {
                let count = converter_request(SHORT_QUANTUM, ratio, &mut fraction);
                let fast = if ratio > 1.0 + drift { count } else { 0 };
                ratio = reader.read_for_converter(now, &mut heard[..count], CONVERTER_CAPACITY);
                fast
            } else {
                ratio = reader.read(now, &mut heard[..SHORT_QUANTUM]);
                if ratio > 1.0 + drift {
                    SHORT_QUANTUM
                } else {
                    0
                }
            };
            let (target, _) = ring.target(now).unwrap();
            (ratio, target - reader.next, fast)
        };
        let advance = |now: Duration, ratio: f64| {
            if converter {
                now.saturating_add(SHORT_PERIOD)
            } else {
                now.saturating_add(SHORT_PERIOD.div_f64(ratio))
            }
        };

        for _ in 0..WARMUP_READS {
            let (current_ratio, _, _) = step(now);
            now = advance(now, current_ratio);
        }

        let mut caught_up_fast = false;
        let mut final_lag = 0;
        let mut recovered = false;
        for slip in 1..=SLIPS {
            // One missed cycle adds a full period on top of the normal read interval.
            now = now.saturating_add(SHORT_PERIOD);
            let reads = if slip < SLIPS {
                READS_BETWEEN_SLIPS
            } else {
                RECOVERY_READS
            };
            let mut fast_frames = 0_usize;
            for _ in 0..reads {
                let (current_ratio, lag, fast) = step(now);
                fast_frames = fast_frames.saturating_add(fast);
                if slip >= 2 && current_ratio > 1.0 + drift {
                    caught_up_fast = true;
                }
                if slip == SLIPS {
                    final_lag = lag;
                    if lag <= bound {
                        recovered = true;
                    }
                }
                now = advance(now, current_ratio);
            }
            assert!(
                fast_frames <= max_fast_frames,
                "converter {converter}, slip {slip}: {fast_frames} fast frames exceeded {max_fast_frames}"
            );
        }
        assert!(
            caught_up_fast,
            "converter {converter}: repeated one-cycle slips never armed catch-up above drift (final lag {final_lag} frames)"
        );
        assert!(
            recovered,
            "converter {converter}: lag never returned within {bound} frames after {RECOVERY_READS} reads (final lag {final_lag} frames)"
        );
    }
}

#[test]
fn repeated_512_frame_slips_keep_the_tail_at_the_recorder_deadline() {
    const SHORT_QUANTUM: usize = 683;
    const SHORT_PERIOD: Duration = Duration::from_nanos(10_671_875);
    const FIRST_SLIP: u32 = 20;
    const SLIP_EVERY: u32 = 28;
    const SLIPS: u32 = 6;
    let stalls: Vec<Duration> = (0..SLIPS)
        .map(|index| SHORT_PERIOD.saturating_mul(FIRST_SLIP + index * SLIP_EVERY))
        .collect();
    let duration = SHORT_PERIOD.saturating_mul(FIRST_SLIP + SLIPS * SLIP_EVERY);
    let (queued, missed) = stopped_recording_with(
        Path::Dictation,
        DOAP_LATENCY_MS,
        SHORT_QUANTUM,
        SHORT_PERIOD.saturating_mul(2),
        &stalls,
        duration,
    );
    assert_eq!(
        missed, 0,
        "repeated 512-frame slips left {queued} frames queued at stop and {missed} missed at the tail deadline"
    );
}

#[test]
fn a_missed_cycle_does_not_end_an_anchor_correction_early() {
    const SHORT_QUANTUM: usize = 683;
    const SHORT_PERIOD: Duration = Duration::from_nanos(10_671_875);
    const CAPACITY: usize = 2 * SHORT_QUANTUM;
    const WARMUP_READS: usize = 20;
    const ADVANCE_MS: i64 = 12;
    const READS_BEFORE_SLIP: usize = 4;
    const READS_AFTER_SLIP: usize = 150;
    let bound = i64::from(REALIGN_MS) * i64::from(crate::FRAMES_PER_MS);
    // The taper hands back to steering a fraction of a millisecond above the floor.
    let near_floor = i64::from(OPENING_EXIT_MS + 1) * i64::from(crate::FRAMES_PER_MS);
    for (missed, converter) in [(1, false), (1, true), (2, false), (2, true)] {
        let ring = Arc::new(Ring::new());
        let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
        ring.start_run(Path::Dictation);
        ring.publish(0);
        resync.request();
        let mut now = Duration::from_millis(u64::from(DOAP_LATENCY_MS)) + SHORT_PERIOD;
        let mut heard = [0.0; CAPACITY];
        let (mut ratio, mut fraction) = (1.0, 0.0);
        let mut step = |reader: &mut Reader, now: Duration| {
            let end = scaled(ns_of(now), RATE_HZ, NS_PER_SECOND);
            ring.write((ring.end()..end).map(|_| SPEECH_FLOOR));
            if converter {
                let count = converter_request(SHORT_QUANTUM, ratio, &mut fraction);
                ratio = reader.read_for_converter(now, &mut heard[..count], CAPACITY);
                let (target, _) = ring.target(now).unwrap();
                (now.saturating_add(SHORT_PERIOD), target - reader.next)
            } else {
                ratio = reader.read(now, &mut heard[..SHORT_QUANTUM]);
                let (target, _) = ring.target(now).unwrap();
                (
                    now.saturating_add(SHORT_PERIOD.div_f64(ratio)),
                    target - reader.next,
                )
            }
        };
        for _ in 0..WARMUP_READS {
            (now, _) = step(&mut reader, now);
        }
        assert_eq!(reader.catch_up_left, 0);

        ring.publish(-ADVANCE_MS * NS_PER_MS);
        for _ in 0..READS_BEFORE_SLIP {
            (now, _) = step(&mut reader, now);
            assert_eq!(reader.catch_up_floor, OPENING_EXIT_MS);
        }
        now = now.saturating_add(SHORT_PERIOD.saturating_mul(missed));
        let (mut lag, mut slipped) = (0, 0);
        for read in 0..READS_AFTER_SLIP {
            (now, lag) = step(&mut reader, now);
            if read == 0 {
                slipped = lag;
            }
        }
        assert!(
            slipped > bound,
            "{missed} missed, converter {converter}: {slipped} frames after the slip"
        );
        assert!(
            lag <= near_floor,
            "{missed} missed, converter {converter}: the anchor correction stopped at {lag} frames of lag, not near {OPENING_EXIT_MS} ms"
        );
    }
}

#[test]
fn only_a_read_late_by_more_than_half_its_length_renews_the_budget() {
    const SHORT_QUANTUM: usize = 683;
    const WARMUP_READS: usize = 20;
    const ADVANCE_MS: i64 = 12;
    const READS_BEFORE_LATE: usize = 4;
    // One sample at 64 kHz, so every time below lands on a whole sample.
    const SAMPLE_NS: u64 = 15_625;
    for quantum in [SHORT_QUANTUM, QUANTUM] {
        let frames = i64::try_from(quantum).unwrap();
        let period = Duration::from_nanos(u64::try_from(quantum).unwrap() * SAMPLE_NS);
        for late in [frames / 2, frames / 2 + 1] {
            let ring = Arc::new(Ring::new());
            let (mut reader, resync) = Reader::new(Arc::clone(&ring), Arc::default());
            ring.start_run(Path::Dictation);
            ring.publish(0);
            resync.request();
            let mut now = Duration::from_millis(u64::from(DOAP_LATENCY_MS)) + period;
            let mut heard = vec![0.0; quantum];
            let mut read = |reader: &mut Reader, now: Duration| {
                let end = scaled(ns_of(now), RATE_HZ, NS_PER_SECOND);
                ring.write((ring.end()..end).map(|_| SPEECH_FLOOR));
                reader.read(now, &mut heard);
            };
            for _ in 0..WARMUP_READS {
                read(&mut reader, now);
                now += period;
            }
            ring.publish(-ADVANCE_MS * NS_PER_MS);
            read(&mut reader, now);
            now += period;
            let fresh = reader.catch_up_left;
            assert!(fresh > 0, "{quantum}: the anchor advance armed no budget");
            for _ in 1..READS_BEFORE_LATE {
                read(&mut reader, now);
                now += period;
            }
            assert!(
                reader.catch_up_left < fresh,
                "{quantum}: no fast read spent the budget"
            );

            now += Duration::from_nanos(u64::try_from(late).unwrap() * SAMPLE_NS);
            read(&mut reader, now);
            assert_eq!(
                reader.catch_up_left == fresh,
                late > frames / 2,
                "{quantum} frame read {late} frames late"
            );
        }
    }
}
