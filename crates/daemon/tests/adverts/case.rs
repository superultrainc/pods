//! The exact case reading kept across a daemon restart, read back under the clear nibble of the first advert after it, until a nibble rules it out.

use std::fs;

use pods_fake::Profile;
use pods_samples::advert::{HEADER_LEN, SEALED_LEN};

use super::support::advert::{HEADER, keyed, ours};
use super::support::{HANG_LIMIT, wait_for};
use super::tests::{CASE_AT, wait_intake};

/// The case nibble of 80 percent and not charging.
const NIBBLE_80: u8 = 0x08;
/// The case nibble of 90 percent and not charging, which rules out a kept 83 though it is less than ten away.
const NIBBLE_90: u8 = 0x09;
/// Primary 80 charging, secondary 60, case 83 not charging.
const EXACT_83_PAYLOAD: [u8; SEALED_LEN] =
    [0x00, 0xd0, 0x3c, 0x53, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// The same buds with the case unknown, as worn pods seal it.
const NO_CASE_PAYLOAD: [u8; SEALED_LEN] =
    [0x00, 0xd0, 0x3c, 0x7f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

fn nibble_header(nibble: u8) -> [u8; HEADER_LEN] {
    let mut header = HEADER;
    header[CASE_AT] = nibble;
    header
}

#[test]
fn a_restart_keeps_the_exact_case_under_the_clear_nibble() {
    let mut rig = keyed();
    let device = rig.add_pods(Profile::default());
    rig.session().store_sample_keys(Some(device.address));
    rig.start();
    wait_intake(&rig, "listening");
    let exact = ours(nibble_header(NIBBLE_80), EXACT_83_PAYLOAD);
    let advertiser = rig.bluez().advertise(&exact.address, &exact.data);
    rig.wait_status("the exact case", |status| status["case"]["level"] == 83);
    wait_for("case.json holding 83", || {
        let text = fs::read_to_string(rig.session().case_file()).ok()?;
        text.contains("\"level\":83").then_some(())
    });
    drop(advertiser);
    assert!(rig.stop(HANG_LIMIT).success());

    rig.start();
    wait_intake(&rig, "listening");
    let coarse = ours(nibble_header(NIBBLE_80), NO_CASE_PAYLOAD);
    let advertiser = rig.bluez().advertise(&coarse.address, &coarse.data);
    let status = rig.wait_status("the first advert after the restart", |status| {
        status["left"]["level"] == 80
    });
    assert_eq!(status["case"]["level"], 83, "{status}");
    assert_eq!(status["case"]["charging"], false, "{status}");

    let topped_up = ours(nibble_header(NIBBLE_90), NO_CASE_PAYLOAD);
    advertiser.update(&topped_up.data);
    rig.wait_status("a nibble that rules out the kept 83", |status| {
        status["case"]["level"] == 90
    });
    rig.finish();
}
