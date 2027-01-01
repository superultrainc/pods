use std::fs;
use std::future::poll_fn;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::Duration;

use pods_core::ca_restore::CaRestore;
use pods_core::command::{Command, CommandError, Outcome};
use pods_core::link::{Event, Signal};
use pods_core::policy::audio::{AudioFact, Recorders};
use pods_core::policy::dictation::MODE_SETTLE_MS;
use pods_core::policy::{
    CaRequest, DictationFact, DictationRequest, Effect, Fact, MicFact, MicRequest, OpenId,
};
use pods_core::state::State;
use pods_fake::pair;
use pods_proto::control::{ControlCommand, ControlId};
use pods_proto::doap::STOP_REASON_UNSOLICITED;
use pods_proto::ear::EarReport;
use pods_proto::model::Model;
use pods_samples::{MODEL_NUMBER, battery, features_ack, handshake_ack};
use pods_sys::l2cap::{Channel, Received};
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use super::super::{Driver, Input, Open, REQUEST_QUEUE, Turn, queue};
use super::{HANG_LIMIT, device, refusing, unread_outlets};
use crate::daemon::ca_restore_file::{self, FILE_NAME, LoadOutcome};
use crate::daemon::hub::Hub;
use crate::daemon::prefs::RETRY_PAUSE;

const MODE_SETTLE: Duration = Duration::from_millis(MODE_SETTLE_MS);

pub(super) fn linked_driver(path: &Path, loaded: LoadOutcome) -> (Driver, Channel) {
    let (link, _inputs) = queue();
    let (requests, _answers) = mpsc::channel(REQUEST_QUEUE);
    let hub = Hub::new(link.clone(), State::default());
    let mut driver = Driver::new(hub, link, requests, refusing(), unread_outlets(), None);
    driver.open_ca_record(path.to_owned(), loaded);
    let mut state = State::default();
    for event in [
        Event::DeviceUp(device()),
        Event::ChannelOpened,
        Event::Packet(&handshake_ack()),
        Event::Packet(&features_ack()),
        Event::Packet(&battery()),
    ] {
        drop(driver.machine.step(&mut state, event, Duration::ZERO));
    }
    assert_eq!(driver.machine.connected_device(), Some(device()));
    state.model = Model::AirPodsPro3;
    driver.hub.publish(state);
    let (host, peer) = pair();
    driver.channel = Some(Open::watch(host).unwrap());
    (driver, peer)
}

/// Arms a linked Pro 3 with CA on and gives the open ID the mic would use.
pub(super) fn armed(driver: &mut Driver) -> OpenId {
    let mut state = driver.hub.state();
    state.ear = EarReport::from_in_ear(true, true);
    state.conversational_awareness = true;
    state.model_number = MODEL_NUMBER.to_owned();
    state.mic_models.confirm(MODEL_NUMBER);
    driver.hub.publish(state.clone());
    let now = driver.started.elapsed();
    let on = Signal::ConversationalAwarenessReported {
        enabled: true,
        admitted: true,
    };
    let mut source = OpenId::default();
    for fact in [
        Fact::Link(Signal::Up { device: device() }),
        Fact::Link(on),
        Fact::Changed,
        Fact::Dictation(DictationFact::Armed),
    ] {
        for effect in driver.policy.step(&state, fact, now) {
            if let Effect::Mic(MicRequest::Open { id, .. }) = effect {
                source = id;
            }
        }
    }
    source
}

/// Brings a recording to its first refused START with CA on, so the policy asks for the suspension.
pub(super) fn refuse_start(driver: &mut Driver) -> OpenId {
    let source = armed(driver);
    let state = driver.hub.state();
    let now = driver.started.elapsed();
    let spoken = Recorders {
        dictation: 1,
        other: 0,
    };
    for fact in [
        Fact::Mic(MicFact::Up(source)),
        Fact::Audio(AudioFact::Recorders(spoken)),
        Fact::Mic(MicFact::Recording(source, true)),
    ] {
        drop(driver.policy.step(&state, fact, now));
    }
    driver.started = driver.started.checked_sub(MODE_SETTLE).unwrap();
    let now = driver.started.elapsed();
    let started = driver.policy.step(&state, Fact::Tick, now);
    let start = Effect::Dictation(DictationRequest::Start);
    assert!(started.contains(&start), "{started:?}");
    let refused = DictationFact::Refused {
        reason: STOP_REASON_UNSOLICITED,
    };
    driver.observe(Fact::Dictation(refused));
    let now = driver.started.elapsed();
    assert!(driver.policy.ca_suspend_wanted(device(), now));
    source
}

/// Lets the real writer finish every job the driver has due, as its own turns would.
async fn settle(driver: &mut Driver) {
    driver.advance_ca();
    while driver.ca.in_flight() {
        let answer = poll_fn(|context| driver.ca.poll_answer(context));
        let answer = timeout(HANG_LIMIT, answer).await.unwrap();
        driver.take_ca_answer(answer);
        driver.advance_ca();
    }
}

fn nothing_owed() -> LoadOutcome {
    LoadOutcome::Loaded(CaRestore::default())
}

#[test]
fn an_unwritable_restore_record_keeps_ca_on_and_tells_the_policy() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sandbox = tempfile::tempdir().unwrap();
            let path = sandbox.path().join(FILE_NAME);
            let target = sandbox.path().join("target");
            fs::write(&target, b"unchanged").unwrap();
            symlink(&target, &path).unwrap();
            let (mut driver, peer) = linked_driver(&path, nothing_owed());

            refuse_start(&mut driver);
            settle(&mut driver).await;

            let mut buffer =
                ControlCommand::switch(ControlId::CONVERSATIONAL_AWARENESS, false).frame();
            assert_eq!(peer.try_recv(&mut buffer).unwrap(), Received::TimedOut);
            assert!(matches!(
                driver.fed_back.pop_front(),
                Some(Input::CaSuspendFailed)
            ));
            assert!(driver.policy.ca_restore_devices().is_empty());
            assert_eq!(fs::read(&target).unwrap(), b"unchanged");
        });
}

#[test]
fn a_failed_restore_write_keeps_the_record_for_reconnect() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sandbox = tempfile::tempdir().unwrap();
            let path = sandbox.path().join(FILE_NAME);
            let mut owed = CaRestore::default();
            owed.insert(device());
            ca_restore_file::save(&path, &owed).unwrap();
            let (mut driver, peer) = linked_driver(&path, LoadOutcome::Loaded(owed.clone()));
            drop(peer);

            driver.route_ca(CaRequest::Restore(device()));

            assert!(matches!(
                driver.fed_back.pop_front(),
                Some(Input::SendFailed)
            ));
            assert_eq!(ca_restore_file::read(&path).unwrap(), owed);
            assert_eq!(*driver.policy.ca_restore_devices(), owed);
        });
}

#[test]
fn a_record_that_would_not_clear_is_cleared_after_the_retry_pause() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sandbox = tempfile::tempdir().unwrap();
            let path = sandbox.path().join(FILE_NAME);
            let mut owed = CaRestore::default();
            owed.insert(device());
            let (mut driver, _peer) = linked_driver(&path, LoadOutcome::Loaded(owed.clone()));
            fs::create_dir(&path).unwrap();
            driver.route_ca(CaRequest::Clear(device()));
            assert!(driver.policy.ca_restore_devices().is_empty());
            settle(&mut driver).await;

            fs::remove_dir(&path).unwrap();
            ca_restore_file::save(&path, &owed).unwrap();
            driver.tick();
            settle(&mut driver).await;
            assert_eq!(ca_restore_file::read(&path).unwrap(), owed);
            driver.started = driver.started.checked_sub(RETRY_PAUSE).unwrap();
            let (_link, mut inputs) = queue();
            let turn = timeout(HANG_LIMIT, driver.wait(&mut inputs)).await.unwrap();
            assert!(matches!(turn, Turn::Tick));
            driver.tick();
            settle(&mut driver).await;
            assert!(!path.exists());
        });
}

#[test]
fn removing_a_device_clears_only_its_disk_record() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sandbox = tempfile::tempdir().unwrap();
            let path = sandbox.path().join(FILE_NAME);
            let mut owed = CaRestore::default();
            let other = [2, 0, 0, 0, 0, 2].into();
            owed.insert(device());
            owed.insert(other);
            ca_restore_file::save(&path, &owed).unwrap();
            let (mut driver, _peer) = linked_driver(&path, LoadOutcome::Loaded(owed.clone()));

            driver.step(Event::DeviceGone(device()));
            settle(&mut driver).await;

            owed.remove(device());
            assert_eq!(ca_restore_file::read(&path).unwrap(), owed);
            assert_eq!(*driver.policy.ca_restore_devices(), owed);
        });
}

#[test]
fn an_explicit_write_clears_disk_only_debt_and_keeps_the_other_device() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            for enabled in [false, true] {
                let sandbox = tempfile::tempdir().unwrap();
                let path = sandbox.path().join(FILE_NAME);
                let other = [2, 0, 0, 0, 0, 2].into();
                let mut disk = CaRestore::default();
                disk.insert(other);
                disk.insert(device());
                ca_restore_file::save(&path, &disk).unwrap();
                let (mut driver, peer) = linked_driver(&path, nothing_owed());
                let (reply, answer) = oneshot::channel();

                driver.take(Input::Command {
                    command: Command::SetConversationalAwareness(enabled),
                    reply,
                });
                settle(&mut driver).await;

                disk.remove(device());
                assert_eq!(ca_restore_file::read(&path).unwrap(), disk, "{enabled}");
                assert_eq!(*driver.policy.ca_restore_devices(), disk, "{enabled}");
                let mut buffer =
                    ControlCommand::switch(ControlId::CONVERSATIONAL_AWARENESS, enabled).frame();
                let expected = buffer;
                assert_eq!(
                    peer.try_recv(&mut buffer).unwrap(),
                    Received::Sdu(buffer.len())
                );
                assert_eq!(buffer, expected);
                driver.tick();
                assert_eq!(answer.await.unwrap(), Outcome::Sent);
            }
        });
}

#[test]
fn an_explicit_write_that_never_left_keeps_the_restore_owed() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            for (enabled, disk_only) in [(false, false), (true, false), (true, true)] {
                let sandbox = tempfile::tempdir().unwrap();
                let path = sandbox.path().join(FILE_NAME);
                let mut owed = CaRestore::default();
                owed.insert([2, 0, 0, 0, 0, 2].into());
                owed.insert(device());
                ca_restore_file::save(&path, &owed).unwrap();
                let known = if disk_only {
                    CaRestore::default()
                } else {
                    owed.clone()
                };
                let (mut driver, peer) = linked_driver(&path, LoadOutcome::Loaded(known));
                drop(peer);
                let (reply, mut answer) = oneshot::channel();

                driver.take(Input::Command {
                    command: Command::SetConversationalAwareness(enabled),
                    reply,
                });
                settle(&mut driver).await;
                let failed = driver.fed_back.pop_front().unwrap();
                assert!(matches!(failed, Input::SendFailed));
                driver.take(failed);
                settle(&mut driver).await;

                let refused = Outcome::Refused(CommandError::NotConnected);
                assert_eq!(answer.try_recv().unwrap(), refused);
                assert_eq!(driver.machine.connected_device(), None);
                assert_eq!(ca_restore_file::read(&path).unwrap(), owed, "{enabled}");
                assert_eq!(*driver.policy.ca_restore_devices(), owed, "{enabled}");
            }
        });
}

async fn set_ca(driver: &mut Driver, enabled: bool) -> Outcome {
    let (reply, mut answer) = oneshot::channel();
    driver.take(Input::Command {
        command: Command::SetConversationalAwareness(enabled),
        reply,
    });
    settle(driver).await;
    driver.tick();
    answer.try_recv().unwrap()
}

#[test]
fn a_refused_clear_puts_back_a_record_that_was_already_removed() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sandbox = tempfile::tempdir().unwrap();
            let directory = sandbox.path();
            assert!(directory.is_absolute());
            let path = directory.join(FILE_NAME);
            let mut disk = CaRestore::default();
            disk.insert(device());
            ca_restore_file::save(&path, &disk).unwrap();
            let (mut driver, _peer) = linked_driver(&path, nothing_owed());

            let original = fs::metadata(directory).unwrap().permissions();
            // Write and search permit unlink, while opening the directory for fsync requires read.
            fs::set_permissions(directory, fs::Permissions::from_mode(0o300)).unwrap();
            let refused = [
                set_ca(&mut driver, false).await,
                set_ca(&mut driver, false).await,
            ];
            fs::set_permissions(directory, original).unwrap();
            assert_eq!(refused, [Outcome::Refused(CommandError::CaRestore); 2]);
            assert_eq!(ca_restore_file::read(&path).unwrap(), disk);

            // A sync that fails after the removal leaves the record gone while the restore is owed.
            fs::remove_file(&path).unwrap();
            driver.started = driver.started.checked_sub(RETRY_PAUSE).unwrap();
            driver.tick();
            settle(&mut driver).await;
            assert_eq!(ca_restore_file::read(&path).unwrap(), disk);
            assert_eq!(set_ca(&mut driver, false).await, Outcome::Sent);
            assert!(!path.exists());
        });
}

#[test]
fn an_unread_record_is_adopted_without_what_was_cleared_meanwhile() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sandbox = tempfile::tempdir().unwrap();
            let path = sandbox.path().join(FILE_NAME);
            let other = [2, 0, 0, 0, 0, 2].into();
            let mut disk = CaRestore::default();
            disk.insert(other);
            disk.insert(device());
            ca_restore_file::save(&path, &disk).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
            let (mut driver, _peer) = linked_driver(&path, LoadOutcome::Unreadable);

            assert_eq!(set_ca(&mut driver, true).await, Outcome::Sent);
            let refused = set_ca(&mut driver, false).await;
            assert_eq!(refused, Outcome::Refused(CommandError::CaRestore));

            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(ca_restore_file::read(&path).unwrap(), disk);
            driver.started = driver.started.checked_sub(RETRY_PAUSE).unwrap();
            driver.tick();
            settle(&mut driver).await;
            disk.remove(device());
            assert_eq!(ca_restore_file::read(&path).unwrap(), disk);
            assert_eq!(*driver.policy.ca_restore_devices(), disk);
        });
}

#[test]
fn a_device_forgotten_while_the_record_is_unread_is_not_owed_later() {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let sandbox = tempfile::tempdir().unwrap();
            let path = sandbox.path().join(FILE_NAME);
            let forgotten = [2, 0, 0, 0, 0, 2].into();
            let mut disk = CaRestore::default();
            disk.insert(forgotten);
            ca_restore_file::save(&path, &disk).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
            let (mut driver, _peer) = linked_driver(&path, LoadOutcome::Unreadable);

            driver.step(Event::DeviceGone(forgotten));
            settle(&mut driver).await;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            refuse_start(&mut driver);
            settle(&mut driver).await;

            let mut owed = CaRestore::default();
            owed.insert(device());
            assert_eq!(ca_restore_file::read(&path).unwrap(), owed);
        });
}
