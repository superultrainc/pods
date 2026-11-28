//! Support tests: the driver fills a blank case from a fresh kept reading, before an advert's nibble and at publish, and keeps each new one.

use pods_core::case_memory::{CaseMemory, TTL_SECS};
use pods_core::link::SavedKeys;
use pods_core::policy::{Fact, Sighting};
use pods_core::state::State;
use pods_proto::battery::{Batteries, Charge};
use pods_proto::keys::{Key, ProximityKeys};
use pods_samples::advert::{HEADER_LEN, Keys, SEALED_LEN, advert_of};
use pods_samples::{IDENTITY_KEY, PAYLOAD_KEY};
use tokio::sync::{mpsc, watch};

use super::super::{Driver, Outlets, REQUEST_QUEUE, queue};
use super::{device, refusing, unread_outlets};
use crate::daemon::case_file::unix_now;
use crate::daemon::hub::Hub;

const KEPT: Charge = Charge {
    level: 83,
    charging: false,
};

/// Our pods worn, the case nibble at 80 percent and not charging.
const NIBBLE_80_HEADER: [u8; HEADER_LEN] = [
    0x07, 0x19, 0x01, 0x27, 0x20, 0x62, 0x88, 0x08, 0x00, 0x00, 0x04,
];
/// Primary 80 charging, secondary 60, and the case unknown, as worn pods seal it.
const NO_CASE_PAYLOAD: [u8; SEALED_LEN] =
    [0x00, 0xd0, 0x3c, 0x7f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const RANDOM: [u8; 3] = [0x40, 0x00, 0x01];
const OTHER_IDENTITY: [u8; 16] = [0x11; 16];

/// A driver nobody runs, holding `kept` as the last case reading.
fn driver(kept: Option<CaseMemory>) -> (Driver, Hub, watch::Receiver<Option<CaseMemory>>) {
    keyed_driver(kept, None)
}

/// A driver nobody runs, holding `kept` and the sample keys bound to `device()` when `keys` is set.
fn keyed_driver(
    kept: Option<CaseMemory>,
    keys: Option<SavedKeys>,
) -> (Driver, Hub, watch::Receiver<Option<CaseMemory>>) {
    let (link, _inputs) = queue();
    let hub = Hub::new(link.clone(), State::default());
    let (requests, _unread) = mpsc::channel(REQUEST_QUEUE);
    let (case, memory) = watch::channel(kept);
    let outlets = Outlets {
        case,
        ..unread_outlets()
    };
    let driver = Driver::new(hub.clone(), link, requests, refusing(), outlets, keys);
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

fn sample_keys() -> SavedKeys {
    SavedKeys {
        keys: ProximityKeys {
            identity: Key::from_bytes(IDENTITY_KEY),
            payload: Key::from_bytes(PAYLOAD_KEY),
        },
        device: Some(device()),
    }
}

/// The worn advert with no decrypted case, from pods of `identity`.
fn nibble_only(identity: [u8; 16]) -> Fact {
    let keys = Keys {
        identity,
        payload: PAYLOAD_KEY,
    };
    let advert = advert_of(NIBBLE_80_HEADER, NO_CASE_PAYLOAD, &keys, RANDOM);
    Fact::Advert(Sighting {
        address: advert.address.parse().unwrap(),
        data: advert.data,
    })
}

#[test]
fn the_first_advert_after_a_restart_keeps_the_exact_case_over_the_nibble() {
    let (mut driver, hub, memory) = keyed_driver(Some(seen_at(unix_now())), Some(sample_keys()));
    driver.observe(nibble_only(IDENTITY_KEY));
    assert_eq!(hub.state().batteries.case, Some(KEPT));
    assert_eq!(memory.borrow().map(|kept| kept.charge), Some(KEPT));
}

#[test]
fn an_advert_from_other_pods_leaves_the_case_blank() {
    let (mut driver, hub, _memory) = keyed_driver(Some(seen_at(unix_now())), Some(sample_keys()));
    driver.observe(nibble_only(OTHER_IDENTITY));
    assert_eq!(hub.state().batteries.case, None);
}
