//! Unexpected drops while worn reconnect with backoff when BlueZ 5.83+ reports a non-local reason.

use std::time::Duration;

use pods_core::policy::{WORN_DROP_BACKOFF_MS, WORN_NO_CONNECT_LINE};
use pods_fake::Profile;
use pods_samples::advert::HEADER_LEN;
use zbus::OwnedVariant;

use super::support::advert::{HEADER, PAYLOAD, keyed, ours};
use super::support::bluez::monitor::Advertiser;
use super::support::bluez::{Call, DeviceMethod};
use super::support::rig::{Device, Rig};
use super::support::{pause, wait_for};
use super::tests::{CASE_AT, QUIET, wait_intake};

const CONNECTION_AT: usize = 10;
const OTHER_HOST: u8 = 0x04;
const REASON_REMOTE: &str = "org.bluez.Reason.Remote";
const REASON_LOCAL: &str = "org.bluez.Reason.Local";
const HALF_BACKOFF: Duration = Duration::from_millis(WORN_DROP_BACKOFF_MS[0] / 2);
/// Past the end of the backoff, whose clock starts just before the test's.
const BACKOFF_MARGIN: Duration = Duration::from_millis(250);

fn worn_header(connection: u8, case_nibble: u8) -> [u8; HEADER_LEN] {
    let mut header = HEADER;
    header[CONNECTION_AT] = connection;
    header[CASE_AT] = case_nibble;
    header
}

fn connect_calls(rig: &Rig) -> Vec<Call> {
    rig.bluez()
        .calls()
        .into_iter()
        .filter(|call| call.method == DeviceMethod::Connect)
        .collect()
}

/// Refreshes the worn advert halfway through the backoff, which must dial nothing, then past its end.
fn refresh_through_backoff(rig: &Rig, advertiser: &Advertiser) {
    pause(HALF_BACKOFF);
    advertiser.update(&ours(worn_header(0x00, 0x05), PAYLOAD).data);
    pause(QUIET);
    assert!(connect_calls(rig).is_empty(), "dialed before the backoff");
    pause(HALF_BACKOFF.saturating_add(BACKOFF_MARGIN));
    advertiser.update(&ours(worn_header(0x00, 0x06), PAYLOAD).data);
}

fn linked_worn() -> (Rig, Device) {
    let mut rig = keyed();
    let device = rig.add_pods(Profile {
        keys: Some((pods_samples::IDENTITY_KEY, pods_samples::PAYLOAD_KEY)),
        ..Profile::default()
    });
    rig.start();
    rig.link_up(&device);
    rig.wait_filled();
    (rig, device)
}

#[test]
fn a_worn_remote_drop_reconnects_after_backoff_without_a_wear_edge() {
    let (rig, device) = linked_worn();
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_REMOTE,
        "Connection terminated by remote host",
    );
    rig.bluez()
        .set(&device.path, "Connected", OwnedVariant::from(false));
    wait_intake(&rig, "listening");

    let initial = ours(worn_header(0x00, 0x07), PAYLOAD);
    let advertiser = rig.bluez().advertise(&initial.address, &initial.data);
    rig.wait_status("steady worn advert during backoff", |status| {
        status["right"]["in_ear"] == true
    });
    refresh_through_backoff(&rig, &advertiser);
    let calls = wait_for("BlueZ Connect after worn drop backoff", || {
        let calls = connect_calls(&rig);
        (!calls.is_empty()).then_some(calls)
    });
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].object, device.path.0);
    rig.wait_filled();
    rig.finish();
}

#[test]
fn a_worn_remote_drop_handles_disconnected_signal_after_connected_false() {
    let (rig, device) = linked_worn();
    rig.bluez()
        .set(&device.path, "Connected", OwnedVariant::from(false));
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_REMOTE,
        "Connection terminated by remote host",
    );
    wait_intake(&rig, "listening");

    let initial = ours(worn_header(0x00, 0x07), PAYLOAD);
    let advertiser = rig.bluez().advertise(&initial.address, &initial.data);
    refresh_through_backoff(&rig, &advertiser);
    let calls = wait_for("BlueZ Connect after late Disconnected signal", || {
        let calls = connect_calls(&rig);
        (!calls.is_empty()).then_some(calls)
    });
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].object, device.path.0);
    rig.wait_filled();
    rig.finish();
}

#[test]
fn a_worn_local_disconnect_still_holds_reconnect() {
    let (rig, device) = linked_worn();
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_LOCAL,
        "Connection terminated by local host",
    );
    rig.bluez()
        .set(&device.path, "Connected", OwnedVariant::from(false));
    // A drop reason lifts only a hold still without a reason, so a dial here means `Local` was not taken.
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_REMOTE,
        "Connection terminated by remote host",
    );
    wait_intake(&rig, "listening");

    let initial = ours(worn_header(0x00, 0x07), PAYLOAD);
    let advertiser = rig.bluez().advertise(&initial.address, &initial.data);
    refresh_through_backoff(&rig, &advertiser);
    pause(QUIET);
    assert!(
        connect_calls(&rig).is_empty(),
        "reconnected after local disconnect"
    );
    rig.finish();
}

#[test]
fn a_worn_drop_connected_to_another_host_does_not_reconnect() {
    let (rig, device) = linked_worn();
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_REMOTE,
        "Connection terminated by remote host",
    );
    rig.bluez()
        .set(&device.path, "Connected", OwnedVariant::from(false));
    wait_intake(&rig, "listening");

    let other_host = ours(worn_header(OTHER_HOST, 0x07), PAYLOAD);
    let advertiser = rig.bluez().advertise(&other_host.address, &other_host.data);
    rig.wait_status("advert showing another host", |status| {
        status["right"]["in_ear"] == true
    });
    refresh_through_backoff(&rig, &advertiser);
    pause(QUIET);
    assert!(
        connect_calls(&rig).is_empty(),
        "reconnected after another host took the AirPods"
    );
    rig.finish();
}

#[test]
fn a_refused_disconnect_after_a_worn_drop_stops_the_reconnect() {
    let (rig, device) = linked_worn();
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_REMOTE,
        "Connection terminated by remote host",
    );
    rig.bluez()
        .set(&device.path, "Connected", OwnedVariant::from(false));
    wait_intake(&rig, "listening");

    let output = rig.client(&["do", "disconnect"]);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "The AirPods are not connected.\n"
    );
    let initial = ours(worn_header(0x00, 0x07), PAYLOAD);
    let advertiser = rig.bluez().advertise(&initial.address, &initial.data);
    refresh_through_backoff(&rig, &advertiser);
    pause(QUIET);
    assert!(
        connect_calls(&rig).is_empty(),
        "reconnected after the user asked to disconnect"
    );
    rig.finish();
}

#[test]
fn a_worn_remote_drop_reconnects_when_advert_bytes_never_change() {
    let (rig, device) = linked_worn();
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_REMOTE,
        "Connection terminated by remote host",
    );
    rig.bluez()
        .set(&device.path, "Connected", OwnedVariant::from(false));
    wait_intake(&rig, "listening");

    let steady = ours(worn_header(0x00, 0x07), PAYLOAD);
    let _advertiser = rig.bluez().advertise(&steady.address, &steady.data);
    rig.wait_status("initial worn advert during backoff", |status| {
        status["right"]["in_ear"] == true
    });
    assert!(connect_calls(&rig).is_empty(), "dialed before backoff");

    // Identical bytes repeated with no change; the clock must wake and dial once the backoff elapses.
    let calls = wait_for("BlueZ Connect from clock with unchanged advert", || {
        let calls = connect_calls(&rig);
        (!calls.is_empty()).then_some(calls)
    });
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].object, device.path.0);
    rig.wait_filled();
    rig.finish();
}

#[test]
fn removing_the_device_during_backoff_cancels_the_clock_retry() {
    let (mut rig, device) = linked_worn();
    rig.bluez().emit_disconnected(
        &device.path,
        REASON_REMOTE,
        "Connection terminated by remote host",
    );
    rig.bluez()
        .set(&device.path, "Connected", OwnedVariant::from(false));
    wait_intake(&rig, "listening");

    let steady = ours(worn_header(0x00, 0x07), PAYLOAD);
    let _advertiser = rig.bluez().advertise(&steady.address, &steady.data);
    rig.wait_status("steady worn advert armed backoff", |status| {
        status["left"]["in_ear"] == false && status["right"]["in_ear"] == true
    });

    // Unpairing or removing the AirPods must stop the clock timer rather than waking every backoff.
    rig.bluez().remove(&device.path);
    pause(
        Duration::from_millis(WORN_DROP_BACKOFF_MS[0])
            .saturating_add(BACKOFF_MARGIN)
            .saturating_add(QUIET),
    );
    assert!(
        connect_calls(&rig).is_empty(),
        "dialed after the device was removed"
    );
    let log = rig.daemon().log();
    assert!(
        !log.lines()
            .any(|line| line.starts_with(WORN_NO_CONNECT_LINE)),
        "removed device logged worn-drop retry:\n{log}"
    );
    rig.finish();
}
