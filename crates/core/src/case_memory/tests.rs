//! Support tests: when a kept case reading fills a blank case, when a new one is kept, and the file's shape.

use pods_proto::addr::BdAddr;
use pods_proto::battery::Charge;

use super::{CaseMemory, CaseMemoryError, RENEW_SECS, TTL_SECS, parse, remember, render};
use crate::state::State;

const SEEN: u64 = 1_795_000_000;

fn ours() -> BdAddr {
    BdAddr::from([0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f])
}

fn theirs() -> BdAddr {
    BdAddr::from([0x11; 6])
}

fn charge(level: u8, charging: bool) -> Charge {
    Charge { level, charging }
}

fn kept() -> CaseMemory {
    CaseMemory {
        device: ours(),
        charge: charge(83, false),
        seen: SEEN,
    }
}

#[test]
fn a_fresh_memory_of_the_same_device_fills_only_a_blank_case() {
    let live = charge(40, true);
    let rows = [
        (
            "blank, same device, just seen",
            None,
            Some(ours()),
            SEEN,
            Some(charge(83, false)),
        ),
        (
            "blank, at the hour",
            None,
            Some(ours()),
            SEEN + TTL_SECS,
            Some(charge(83, false)),
        ),
        (
            "blank, past the hour",
            None,
            Some(ours()),
            SEEN + TTL_SECS + 1,
            None,
        ),
        (
            "blank, the clock behind the memory",
            None,
            Some(ours()),
            SEEN - 1,
            None,
        ),
        ("blank, another device", None, Some(theirs()), SEEN, None),
        ("blank, no device", None, None, SEEN, None),
        (
            "a live reading stays",
            Some(live),
            Some(ours()),
            SEEN,
            Some(live),
        ),
    ];
    for (row, case, device, now, wanted) in rows {
        let mut state = State::default();
        state.batteries.case = case;
        let filled = kept().restore(&mut state, device, now);
        assert_eq!(state.batteries.case, wanted, "{row}");
        assert_eq!(filled, case.is_none() && wanted.is_some(), "{row}");
    }
}

#[test]
fn a_steady_reading_is_dated_again_every_renewal() {
    let later = SEEN + 60;
    let renewed = SEEN + RENEW_SECS;
    let expired = SEEN + TTL_SECS + 1;
    let rows = [
        (
            "nothing kept",
            None,
            charge(83, false),
            Some(ours()),
            SEEN,
            Some(kept()),
        ),
        (
            "the same reading, a minute on",
            Some(kept()),
            charge(83, false),
            Some(ours()),
            later,
            None,
        ),
        (
            "the same reading, a renewal on",
            Some(kept()),
            charge(83, false),
            Some(ours()),
            renewed,
            Some(CaseMemory {
                seen: renewed,
                ..kept()
            }),
        ),
        (
            "the same reading, past the hour",
            Some(kept()),
            charge(83, false),
            Some(ours()),
            expired,
            Some(CaseMemory {
                seen: expired,
                ..kept()
            }),
        ),
        (
            "the same reading, the clock behind the memory",
            Some(kept()),
            charge(83, false),
            Some(ours()),
            SEEN - 1,
            Some(CaseMemory {
                seen: SEEN - 1,
                ..kept()
            }),
        ),
    ];
    for (row, held, reading, device, now, wanted) in rows {
        assert_eq!(
            remember(held.as_ref(), reading, device, now),
            wanted,
            "{row}"
        );
    }
}

#[test]
fn a_new_reading_or_device_is_kept_and_no_device_keeps_nothing() {
    let later = SEEN + 60;
    let rows = [
        (
            "a new level",
            Some(kept()),
            charge(84, false),
            Some(ours()),
            later,
            Some(CaseMemory {
                charge: charge(84, false),
                seen: later,
                ..kept()
            }),
        ),
        (
            "now charging",
            Some(kept()),
            charge(83, true),
            Some(ours()),
            later,
            Some(CaseMemory {
                charge: charge(83, true),
                seen: later,
                ..kept()
            }),
        ),
        (
            "another device",
            Some(kept()),
            charge(83, false),
            Some(theirs()),
            later,
            Some(CaseMemory {
                device: theirs(),
                seen: later,
                ..kept()
            }),
        ),
        (
            "no device",
            Some(kept()),
            charge(84, false),
            None,
            later,
            None,
        ),
    ];
    for (row, held, reading, device, now, wanted) in rows {
        assert_eq!(
            remember(held.as_ref(), reading, device, now),
            wanted,
            "{row}"
        );
    }
}

#[test]
fn only_a_case_in_another_ten_for_the_same_device_rules_a_record_out() {
    let rows = [
        ("the same ten", Some(charge(80, true)), Some(ours()), false),
        ("the ten above", Some(charge(90, false)), Some(ours()), true),
        ("the ten below", Some(charge(79, false)), Some(ours()), true),
        (
            "another device",
            Some(charge(90, false)),
            Some(theirs()),
            false,
        ),
        ("no device", Some(charge(90, false)), None, false),
        ("a blank case", None, Some(ours()), false),
    ];
    for (row, shown, device, wanted) in rows {
        assert_eq!(kept().ruled_out_by(shown, device), wanted, "{row}");
    }
}

#[test]
fn the_file_reads_back_what_was_written() {
    let text = render(&kept());
    assert_eq!(
        text,
        "{\"charging\":false,\"device\":\"0a1b2c3d4e5f\",\"level\":83,\"seen\":1795000000,\"version\":1}\n"
    );
    assert_eq!(parse(&text), Ok(kept()));
}

#[test]
fn a_damaged_file_names_the_field() {
    let rows = [
        ("[]", CaseMemoryError::NotAnObject),
        ("not json", CaseMemoryError::NotAnObject),
        (r#"{"version":2}"#, CaseMemoryError::Version),
        (
            r#"{"version":1,"device":"0a1b2c3d4e"}"#,
            CaseMemoryError::Device,
        ),
        (
            r#"{"version":1,"device":"0a1b2c3d4e5g"}"#,
            CaseMemoryError::Device,
        ),
        (
            r#"{"version":1,"device":"0a:1b:2c:3d:4e:5f"}"#,
            CaseMemoryError::Device,
        ),
        (
            r#"{"version":1,"device":"0a1b2c3d4e5f","level":101}"#,
            CaseMemoryError::Level,
        ),
        (
            r#"{"version":1,"device":"0a1b2c3d4e5f","level":83}"#,
            CaseMemoryError::Charging,
        ),
        (
            r#"{"version":1,"device":"0a1b2c3d4e5f","level":83,"charging":false,"seen":-1}"#,
            CaseMemoryError::Seen,
        ),
    ];
    for (text, wanted) in rows {
        assert_eq!(parse(text), Err(wanted), "{text}");
    }
}
