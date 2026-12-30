use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::Duration;

use pods_core::ca_restore::CaRestore;
use pods_core::command::{Command, CommandError, Outcome};
use pods_core::link::Event;
use pods_core::policy::CaRequest;
use pods_core::state::State;
use pods_fake::pair;
use pods_proto::control::{ControlCommand, ControlId};
use pods_proto::model::Model;
use pods_samples::{battery, features_ack, handshake_ack};
use pods_sys::l2cap::{Channel, Received};
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use super::super::{Driver, Input, Open, REQUEST_QUEUE, Turn, queue};
use super::{HANG_LIMIT, device, refusing, unread_outlets};
use crate::daemon::ca_restore_file::{self, FILE_NAME};
use crate::daemon::hub::Hub;
use crate::daemon::prefs::RETRY_PAUSE;

fn linked_driver(path: &Path, owed: CaRestore) -> (Driver, Channel) {
    let (link, _inputs) = queue();
    let (requests, _answers) = mpsc::channel(REQUEST_QUEUE);
    let hub = Hub::new(link.clone(), State::default());
    let mut driver = Driver::new(hub, link, requests, refusing(), unread_outlets(), None);
    driver.ca_restore_path = Some(path.to_owned());
    driver.policy.set_ca_restore_devices(owed);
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
            let (mut driver, peer) = linked_driver(&path, CaRestore::default());

            driver.route_ca(CaRequest::Suspend(device()));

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
            let (mut driver, peer) = linked_driver(&path, owed.clone());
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
            let (mut driver, _peer) = linked_driver(&path, owed.clone());
            fs::create_dir(&path).unwrap();
            driver.route_ca(CaRequest::Clear(device()));
            assert!(driver.policy.ca_restore_devices().is_empty());

            fs::remove_dir(&path).unwrap();
            ca_restore_file::save(&path, &owed).unwrap();
            driver.tick();
            assert_eq!(ca_restore_file::read(&path).unwrap(), owed);
            driver.started = driver.started.checked_sub(RETRY_PAUSE).unwrap();
            let (_link, mut inputs) = queue();
            let turn = timeout(HANG_LIMIT, driver.wait(&mut inputs)).await.unwrap();
            assert!(matches!(turn, Turn::Tick));
            driver.tick();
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
            let (mut driver, _peer) = linked_driver(&path, owed.clone());

            driver.step(Event::DeviceGone(device()));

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
                let (mut driver, peer) = linked_driver(&path, CaRestore::default());
                let (reply, answer) = oneshot::channel();

                driver.take(Input::Command {
                    command: Command::SetConversationalAwareness(enabled),
                    reply,
                });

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
                let (mut driver, peer) = linked_driver(&path, known);
                drop(peer);
                let (reply, mut answer) = oneshot::channel();

                driver.take(Input::Command {
                    command: Command::SetConversationalAwareness(enabled),
                    reply,
                });
                let failed = driver.fed_back.pop_front().unwrap();
                assert!(matches!(failed, Input::SendFailed));
                driver.take(failed);

                let refused = Outcome::Refused(CommandError::NotConnected);
                assert_eq!(answer.try_recv().unwrap(), refused);
                assert_eq!(driver.machine.connected_device(), None);
                assert_eq!(ca_restore_file::read(&path).unwrap(), owed, "{enabled}");
                assert_eq!(*driver.policy.ca_restore_devices(), owed, "{enabled}");
            }
        });
}

fn set_ca(driver: &mut Driver, enabled: bool) -> Outcome {
    let (reply, mut answer) = oneshot::channel();
    driver.take(Input::Command {
        command: Command::SetConversationalAwareness(enabled),
        reply,
    });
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
            let (mut driver, _peer) = linked_driver(&path, CaRestore::default());

            let original = fs::metadata(directory).unwrap().permissions();
            // Write and search permit unlink, while opening the directory for fsync requires read.
            fs::set_permissions(directory, fs::Permissions::from_mode(0o300)).unwrap();
            let refused = [(); 2].map(|()| set_ca(&mut driver, false));
            fs::set_permissions(directory, original).unwrap();
            assert_eq!(refused, [Outcome::Refused(CommandError::CaRestore); 2]);
            assert_eq!(ca_restore_file::read(&path).unwrap(), disk);

            // A sync that fails after the removal leaves the record gone while the restore is owed.
            fs::remove_file(&path).unwrap();
            driver.started = driver.started.checked_sub(RETRY_PAUSE).unwrap();
            driver.tick();
            assert_eq!(ca_restore_file::read(&path).unwrap(), disk);
            assert_eq!(set_ca(&mut driver, false), Outcome::Sent);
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
            let (mut driver, _peer) = linked_driver(&path, CaRestore::default());
            driver.ca_unread = Some(CaRestore::default());

            assert_eq!(set_ca(&mut driver, true), Outcome::Sent);
            let refused = set_ca(&mut driver, false);
            assert_eq!(refused, Outcome::Refused(CommandError::CaRestore));

            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(ca_restore_file::read(&path).unwrap(), disk);
            driver.started = driver.started.checked_sub(RETRY_PAUSE).unwrap();
            driver.tick();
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
            let (mut driver, _peer) = linked_driver(&path, CaRestore::default());
            driver.ca_unread = Some(CaRestore::default());

            driver.step(Event::DeviceGone(forgotten));
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            driver.route_ca(CaRequest::Suspend(device()));

            let mut owed = CaRestore::default();
            owed.insert(device());
            assert_eq!(ca_restore_file::read(&path).unwrap(), owed);
        });
}
