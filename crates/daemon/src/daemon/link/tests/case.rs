//! Support tests: the driver's publish fills a blank case from a fresh kept reading and keeps each new one.

use pods_core::case_memory::{CaseMemory, TTL_SECS};
use pods_core::state::State;
use pods_proto::battery::{Batteries, Charge};
use tokio::sync::{mpsc, watch};

use super::super::{Driver, Outlets, REQUEST_QUEUE, queue};
use super::{device, refusing, unread_outlets};
use crate::daemon::case_file::unix_now;
use crate::daemon::hub::Hub;

const KEPT: Charge = Charge {
    level: 83,
    charging: false,
};

/// A driver nobody runs, holding `kept` as the last case reading.
fn driver(kept: Option<CaseMemory>) -> (Driver, Hub, watch::Receiver<Option<CaseMemory>>) {
    let (link, _inputs) = queue();
    let hub = Hub::new(link.clone(), State::default());
    let (requests, _unread) = mpsc::channel(REQUEST_QUEUE);
    let (case, memory) = watch::channel(kept);
    let outlets = Outlets {
        case,
        ..unread_outlets()
    };
    let driver = Driver::new(hub.clone(), link, requests, refusing(), outlets, None);
    (driver, hub, memory)
}

fn seen_at(seen: u64) -> CaseMemory {
    CaseMemory {
        device: device(),
        charge: KEPT,
        seen,
    }
}

fn ours(case: Option<Charge>) -> State {
    State {
        advert_device: Some(device()),
        batteries: Batteries {
            case,
            ..Batteries::default()
        },
        ..State::default()
    }
}

#[test]
fn a_blank_case_takes_a_fresh_kept_reading_of_the_same_device() {
    let now = unix_now();
    let rows = [
        ("fresh", Some(seen_at(now)), Some(KEPT)),
        ("past the hour", Some(seen_at(now - TTL_SECS - 60)), None),
        ("nothing kept", None, None),
    ];
    for (row, kept, wanted) in rows {
        let (driver, hub, _memory) = driver(kept);
        driver.publish(ours(None));
        assert_eq!(hub.state().batteries.case, wanted, "{row}");
    }
}

#[test]
fn a_new_reading_is_kept_and_a_restored_one_keeps_its_time() {
    let seen = unix_now() - 60;
    let (driver, _hub, mut memory) = driver(Some(seen_at(seen)));
    driver.publish(ours(None));
    assert!(
        !memory.has_changed().unwrap(),
        "a restore rewrote the memory"
    );
    let live = Charge {
        level: 84,
        charging: true,
    };
    driver.publish(ours(Some(live)));
    let kept = memory.borrow_and_update().unwrap();
    assert_eq!((kept.device, kept.charge), (device(), live));
    assert!(kept.seen > seen);
}
