//! Support tests: when a kept case reading fills a blank case, when a new one is kept, and the file's shape.

use pods_proto::addr::BdAddr;
use pods_proto::battery::Charge;

use super::{CaseMemory, CaseMemoryError, TTL_SECS, parse, remember, render};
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
fn a_new_reading_is_kept_and_the_same_one_keeps_its_first_time() {
    let later = SEEN + 600;
    let rows = [
        (
            "nothing kept",
            None,
            Some(charge(83, false)),
            Some(ours()),
            Some(kept()),
        ),
        (
            "the same reading",
            Some(kept()),
            Some(charge(83, false)),
            Some(ours()),
            None,
        ),
        (
            "a new level",
            Some(kept()),
            Some(charge(84, false)),
            Some(ours()),
            Some(CaseMemory {
                charge: charge(84, false),
                seen: later,
                ..kept()
            }),
        ),
        (
            "now charging",
            Some(kept()),
            Some(charge(83, true)),
            Some(ours()),
            Some(CaseMemory {
                charge: charge(83, true),
                seen: later,
                ..kept()
            }),
        ),
        (
            "another device",
            Some(kept()),
            Some(charge(83, false)),
            Some(theirs()),
            Some(CaseMemory {
                device: theirs(),
                seen: later,
                ..kept()
            }),
        ),
        ("no reading", Some(kept()), None, Some(ours()), None),
        (
            "no device",
            Some(kept()),
            Some(charge(84, false)),
            None,
            None,
        ),
    ];
    for (row, held, case, device, wanted) in rows {
        let now = if held.is_some() { later } else { SEEN };
        assert_eq!(remember(held.as_ref(), case, device, now), wanted, "{row}");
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
