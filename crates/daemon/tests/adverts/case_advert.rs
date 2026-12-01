//! The case's own advert, `07 11` then one sealed block, through the built daemon: the case and each docked bud on every surface while the pods themselves send nothing.

use std::fs;
use std::time::{Duration, Instant};

use pods_fake::Profile;
use pods_samples::advert::{CASE_ADVERT_LEN, Keys, SEALED_LEN, case_advert_of};
use pods_samples::{CASE, Cell, IDENTITY_KEY, RIGHT};
use serde_json::{Value, json};

use super::support::advert::{CHARGING, HEADER, PAYLOAD, PRIMARY_LEVEL, keyed, keys, ours};
use super::support::bluez::monitor::registration;
use super::support::rig::{Rig, assert_gap};
use super::support::{HANG_LIMIT, wait_for};
use super::tests::{CASE_AT, QUIET, SEEN_WITHIN, picked, surfaces, wait_intake};

/// The case's opened block: the lid shut, the case at 70, both buds at 84 and charging, then its variant and counter.
const CASE_BLOCK: [u8; SEALED_LEN] = [
    0x18, 0x20, 0x0a, 0x46, 0xd4, 0xd4, 0x5b, 0x02, 0, 0, 0, 0, 0xdf, 0xdd, 0x3f, 0,
];
/// A payload key of another case, so ours opens its block into noise.
const OTHER_PAYLOAD: [u8; 16] = [0x22; 16];
/// A static random address, the kind the case sends from, which no identity key resolves.
const CASE_ADDRESS: &str = "CC:00:00:00:00:01";
/// Apple's `12 02` entry the case leads its manufacturer data with, as captured, with its two payload bytes.
const LEADING: [u8; 4] = [0x12, 0x02, 0x64, 0x03];
/// Both lid bytes use bit 3 for the closed position.
const CLOSED: u8 = 0x08;

/// The case's manufacturer data as BlueZ reports it: Apple's `12 02` entry, then the case's own.
fn led(entry: [u8; CASE_ADVERT_LEN]) -> Vec<u8> {
    let mut data = LEADING.to_vec();
    data.extend_from_slice(&entry);
    data
}

/// What the case advert sets: no ear state and no model, as the pods sent nothing.
fn docked() -> Value {
    json!({
        "advert_intake": "listening",
        "case": {"available": true, "charging": false, "level": 70},
        "lid_state": 1,
        "left": {"available": true, "charging": true, "in_ear": false, "level": 84},
        "model_name": "",
        "right": {"available": true, "charging": true, "in_ear": false, "level": 84},
    })
}

/// A keyed rig whose saved keys name its one pair of pods, as a kept case percent needs the AirPods it came from.
fn keyed_pods() -> Rig {
    let mut rig = keyed();
    let device = rig.add_pods(Profile::default());
    rig.session().store_sample_keys(Some(device.address));
    rig
}

/// The keyed rig with its daemon up and reading adverts.
fn listening() -> Rig {
    let mut rig = keyed_pods();
    rig.start();
    wait_intake(&rig, "listening");
    rig
}

#[test]
fn the_cases_own_advert_shows_the_closed_case_and_the_docked_buds_on_every_surface() {
    let rig = listening();
    let sent = Instant::now();
    let _the_case = rig.bluez().advertise(
        CASE_ADDRESS,
        &led(case_advert_of(CASE_BLOCK, &keys(IDENTITY_KEY))),
    );
    rig.wait_status("the case advert in the status", |status| {
        picked(status) == docked()
    });
    assert_gap(
        "a case advert to the status",
        sent,
        Instant::now(),
        &(Duration::ZERO..=SEEN_WITHIN),
    );
    let [status, state_file, mut over_dbus, ctl] = surfaces(&rig);
    assert_eq!(status, docked());
    assert_eq!(state_file, docked());
    assert_eq!(over_dbus["advert_intake_property"], "listening");
    over_dbus
        .as_object_mut()
        .unwrap()
        .remove("advert_intake_property");
    assert_eq!(over_dbus, docked());
    assert_eq!(ctl, docked());
    wait_for("case.json holding the exact 70", || {
        let text = fs::read_to_string(rig.session().case_file()).ok()?;
        text.contains("\"level\":70").then_some(())
    });
    assert!(!rig.status()["connected"].as_bool().unwrap());
    rig.no_dial_for(QUIET);
    assert_eq!(rig.bluez().calls(), registration(rig.adapter()));
    rig.finish();
}

#[test]
fn the_linked_buds_keep_their_own_status_while_the_case_reports_its_lid_and_charging() {
    let mut rig = keyed();
    let device = rig.add_pods(Profile::default());
    rig.session().store_sample_keys(Some(device.address));
    rig.start();
    rig.link_up(&device);
    let linked = rig.wait_filled();

    let mut block = CASE_BLOCK;
    block[3] |= CHARGING;
    let case = rig.bluez().advertise(
        CASE_ADDRESS,
        &led(case_advert_of(block, &keys(IDENTITY_KEY))),
    );
    let charging = json!({"available": true, "charging": true, "level": 70});
    let closed = rig.wait_status(
        "the closed case charging while the buds are linked",
        |status| status["lid_state"] == 1 && status["case"] == charging,
    );
    assert_eq!(closed["left"], linked["left"]);
    assert_eq!(closed["right"], linked["right"]);
    assert_eq!(closed["connected"], true);

    // The buds relay an earlier case reading while sending a new level of their own.
    let left = Cell {
        level: 97,
        charging: false,
    };
    device.pods.set_battery(left, RIGHT, CASE);
    let next = rig.wait_status("the new linked bud reading", |status| {
        status["left"]["level"] == left.level
    });
    assert_eq!(next["case"], charging);

    let bud = ours(HEADER, PAYLOAD);
    let _bud = rig.bluez().advertise(&bud.address, &bud.data);
    block[2] &= !CLOSED;
    block[3] &= !CHARGING;
    case.update(&led(case_advert_of(block, &keys(IDENTITY_KEY))));
    let open = rig.wait_status(
        "the open case unplugged while the buds are linked",
        |status| status["lid_state"] == 0 && status["case"]["charging"] == false,
    );
    assert_eq!(open["left"], next["left"]);
    assert_eq!(open["right"], next["right"]);
    assert_eq!(open["connected"], true);
    assert_eq!(open["advert_intake"], "listening");
    rig.finish();
}

#[test]
fn another_cases_advert_changes_nothing() {
    let rig = listening();
    let before = picked(&rig.status());
    let theirs = led(case_advert_of(
        CASE_BLOCK,
        &Keys {
            identity: IDENTITY_KEY,
            payload: OTHER_PAYLOAD,
        },
    ));
    let _theirs = rig.bluez().advertise(CASE_ADDRESS, &theirs);
    rig.holds_for(SEEN_WITHIN, "the status as it was", |status| {
        picked(status) == before
    });
    assert_eq!(rig.bluez().calls(), registration(rig.adapter()));
    rig.finish();
}

#[test]
fn docked_buds_agree_on_lid_transitions_without_a_case_advert() {
    // Both buds docked with the primary on the left; only one sets its own docked flag.
    const BOTH_DOCKED: u8 = 0x24;
    const SENDER_DOCKED: u8 = 0x40;
    let rig = listening();
    let mut header = HEADER;
    header[5] = BOTH_DOCKED | SENDER_DOCKED;
    header[8] = CLOSED;
    let initial = ours(header, PAYLOAD);
    let bud = rig.bluez().advertise(&initial.address, &initial.data);
    rig.wait_status("the initial closed lid reading", |status| {
        status["lid_state"] == 1
    });

    for (status_bits, lid_byte, lid_state, level) in [
        (BOTH_DOCKED | SENDER_DOCKED, 0, 0, 81),
        (BOTH_DOCKED, 0, 0, 82),
        (BOTH_DOCKED | SENDER_DOCKED, CLOSED, 1, 83),
        (BOTH_DOCKED, CLOSED, 1, 84),
    ] {
        header[5] = status_bits;
        header[8] = lid_byte;
        let mut payload = PAYLOAD;
        payload[1] = CHARGING | level;
        bud.update(&ours(header, payload).data);
        let status = rig.wait_status("the next docked bud advert", |status| {
            status["left"]["level"] == level
        });
        assert_eq!(status["lid_state"], lid_state, "{status}");
    }
    rig.finish();
}

#[test]
fn a_fresh_case_reading_wins_over_stale_bud_lid_and_charge_readings() {
    const RELAYED_CASE: u8 = CHARGING | 0x3c;
    const NO_EXACT_CASE: u8 = 0x7f;
    const RELAYED_CASE_TENTHS: u8 = 0x46;

    let mut rig = listening();
    let direct = docked()["case"].clone();
    let case = rig.bluez().advertise(
        CASE_ADDRESS,
        &led(case_advert_of(CASE_BLOCK, &keys(IDENTITY_KEY))),
    );
    rig.wait_status("the case advert in the status", |status| {
        status["lid_state"] == 1
    });
    // `HEADER` with neither docked flag reports no lid.
    let mut header = HEADER;
    header[5] = 0x20;
    let mut payload = PAYLOAD;
    payload[3] = RELAYED_CASE;
    let undocked = ours(header, payload);
    let bud = rig.bluez().advertise(&undocked.address, &undocked.data);
    let status = rig.wait_status("the undocked bud advert", |status| {
        status["left"]["level"] == PRIMARY_LEVEL
    });
    assert_eq!(status["lid_state"], 1, "{status}");
    assert_eq!(status["case"], direct, "{status}");

    // The buds first report the previous open position, then lag behind the next opening.
    let mut open_case = CASE_BLOCK;
    open_case[2] &= !CLOSED;
    for (lid_byte, expected, level, case_byte) in
        [(0, 1, 81, NO_EXACT_CASE), (CLOSED, 0, 82, RELAYED_CASE)]
    {
        if expected == 0 {
            case.update(&led(case_advert_of(open_case, &keys(IDENTITY_KEY))));
            rig.wait_status("the case reports opening", |status| {
                status["lid_state"] == 0
            });
        }
        let mut header = HEADER;
        header[8] = lid_byte;
        header[CASE_AT] = RELAYED_CASE_TENTHS;
        let mut payload = PAYLOAD;
        payload[1] = CHARGING | level;
        payload[3] = case_byte;
        bud.update(&ours(header, payload).data);
        let status = rig.wait_status("the stale bud advert", |status| {
            status["left"]["level"] == level
        });
        assert_eq!(status["lid_state"], expected, "{status}");
        assert_eq!(status["case"], direct, "{status}");
    }
    assert!(rig.stop(HANG_LIMIT).success());
    let text = fs::read_to_string(rig.session().case_file()).unwrap();
    let kept: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(kept["level"], direct["level"]);
    assert_eq!(kept["charging"], direct["charging"]);
    rig.finish();
}
