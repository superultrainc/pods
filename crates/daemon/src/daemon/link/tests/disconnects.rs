//! Support tests: which drops while worn hold reconnects, by the reason BlueZ gives and when it arrives.

use std::time::Duration;

use pods_core::command::Command;
use pods_core::link::{DeviceAction, End, SavedKeys};
use pods_core::policy::{Fact, MonitorFact, Sighting, WORN_DROP_BACKOFF_MS};
use pods_core::state::State;
use pods_proto::addr::BdAddr;
use pods_proto::keys::{Key, ProximityKeys};
use pods_samples::advert::{HEADER_LEN, Keys, SEALED_LEN, advert_of};
use pods_samples::{IDENTITY_KEY, PAYLOAD_KEY};
use tokio::sync::{mpsc, oneshot};

use super::super::disconnects::DISCONNECT_REASON_WINDOW_MS;
use super::super::{DeviceEvent, DisconnectReason, Driver, Input, REQUEST_QUEUE, Request, queue};
use super::{device, refusing, unread_outlets};
use crate::daemon::hub::Hub;

/// Our pods worn; the last byte is the connection they report.
const WORN_HEADER: [u8; HEADER_LEN] = [
    0x07, 0x19, 0x01, 0x27, 0x20, 0x62, 0x88, 0x08, 0x00, 0x00, 0x00,
];
const CONNECTION_AT: usize = 10;
const DISCONNECTED: u8 = 0x00;
const CONNECTED: u8 = 0x04;
const PAYLOAD: [u8; SEALED_LEN] = [0x00, 0xd0, 0x3c, 0x28, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const RANDOM: [u8; 3] = [0x40, 0x00, 0x01];
const OTHER: [u8; 6] = [0x11; 6];

use DisconnectReason::{Drop, Hold};
use Step::{Disconnect, Down, Lost, Reason, ReasonOfOther, Up, WindowPasses};

#[derive(Debug, Clone, Copy)]
enum Step {
    Up,
    Down,
    Lost,
    Reason(DisconnectReason),
    ReasonOfOther(DisconnectReason),
    WindowPasses,
    /// The command `pods disconnect` sends.
    Disconnect,
}

/// A driver nobody runs, keyed to `device()` and listening to adverts, with the requests it makes.
fn listening_driver() -> (Driver, mpsc::Receiver<Request>) {
    let (link, _inputs) = queue();
    let hub = Hub::new(link.clone(), State::default());
    let (requests, made) = mpsc::channel(REQUEST_QUEUE);
    let keys = SavedKeys {
        keys: ProximityKeys {
            identity: Key::from_bytes(IDENTITY_KEY),
            payload: Key::from_bytes(PAYLOAD_KEY),
        },
        device: Some(device()),
    };
    let mut driver = Driver::new(
        hub,
        link,
        requests,
        refusing(),
        unread_outlets(),
        Some(keys),
    );
    driver.observe(Fact::Monitor(MonitorFact::Registered));
    (driver, made)
}

fn worn_advert(driver: &mut Driver, connection: u8) {
    let mut header = WORN_HEADER;
    header[CONNECTION_AT] = connection;
    let keys = Keys {
        identity: IDENTITY_KEY,
        payload: PAYLOAD_KEY,
    };
    let advert = advert_of(header, PAYLOAD, &keys, RANDOM);
    driver.take(Input::Advert(Sighting {
        address: advert.address.parse().unwrap(),
        data: advert.data,
    }));
}

/// Moves the driver's clock on by `ms`.
fn pass(driver: &mut Driver, ms: u64) {
    driver.started = driver
        .started
        .checked_sub(Duration::from_millis(ms))
        .unwrap();
}

fn act(driver: &mut Driver, step: Step) {
    let event = match step {
        Up => DeviceEvent::Up(device()),
        Down => DeviceEvent::Down(device()),
        Lost => DeviceEvent::Lost,
        Reason(reason) => DeviceEvent::DisconnectReason(device(), reason),
        ReasonOfOther(reason) => DeviceEvent::DisconnectReason(BdAddr::from(OTHER), reason),
        WindowPasses => return pass(driver, DISCONNECT_REASON_WINDOW_MS + 1),
        Disconnect => {
            let (reply, _answer) = oneshot::channel();
            return driver.take(Input::Command {
                command: Command::Disconnect,
                reply,
            });
        }
    };
    driver.take(Input::Device(event));
}

fn dialed(requests: &mut mpsc::Receiver<Request>) -> bool {
    let mut dialed = false;
    while let Ok(request) = requests.try_recv() {
        dialed |=
            matches!(request, Request::Call { call, .. } if call.action == DeviceAction::Connect);
    }
    dialed
}

#[test]
fn only_a_drop_reason_of_the_same_disconnect_lifts_the_hold() {
    let rows: [(&str, &[Step], bool); 16] = [
        ("no reason", &[Down], true),
        ("drop first", &[Reason(Drop), Down], false),
        ("drop late", &[Down, Reason(Drop)], false),
        ("hold first", &[Reason(Hold), Down], true),
        ("hold late", &[Down, Reason(Hold)], true),
        ("hold, then drop", &[Reason(Hold), Down, Reason(Drop)], true),
        (
            "late hold, then drop",
            &[Down, Reason(Hold), Reason(Drop)],
            true,
        ),
        (
            "drop long before",
            &[Reason(Drop), WindowPasses, Down],
            true,
        ),
        ("drop long after", &[Down, WindowPasses, Reason(Drop)], true),
        ("another device first", &[ReasonOfOther(Drop), Down], true),
        ("another device late", &[Down, ReasonOfOther(Drop)], true),
        (
            "drop before a new connection",
            &[Reason(Drop), Up, Down],
            true,
        ),
        ("drop after BlueZ left", &[Down, Lost, Reason(Drop)], true),
        ("pods disconnect", &[Disconnect, Down, Reason(Drop)], true),
        (
            "pods disconnect before a late drop",
            &[Down, Disconnect, Reason(Drop)],
            true,
        ),
        (
            "pods disconnect during a recovery",
            &[Reason(Drop), Down, Disconnect],
            true,
        ),
    ];
    for (row, steps, held) in rows {
        let (mut driver, _requests) = listening_driver();
        worn_advert(&mut driver, DISCONNECTED);
        act(&mut driver, Up);
        for step in steps {
            act(&mut driver, *step);
        }
        assert_eq!(driver.policy.manual_disconnect_held(), held, "{row}");
    }
}

/// BlueZ connects each time and the channel never opens, with the reason on either side of the drop.
#[test]
fn connections_that_never_bring_the_link_up_spend_the_attempts() {
    for order in [[Reason(Drop), Down], [Down, Reason(Drop)]] {
        let (mut driver, mut requests) = listening_driver();
        worn_advert(&mut driver, DISCONNECTED);
        let mut fail = |driver: &mut Driver, wait| {
            act(driver, Up);
            worn_advert(driver, CONNECTED);
            for step in order {
                act(driver, step);
            }
            driver.take(Input::Ended(End::ConnectFailed));
            pass(driver, wait);
            worn_advert(driver, DISCONNECTED);
            dialed(&mut requests)
        };
        for wait in WORN_DROP_BACKOFF_MS {
            assert!(fail(&mut driver, wait), "{order:?} after {wait} ms");
        }
        assert!(!fail(&mut driver, WORN_DROP_BACKOFF_MS[2]), "{order:?}");
    }
}
