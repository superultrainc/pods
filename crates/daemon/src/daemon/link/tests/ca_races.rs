//! CA record jobs that end late: the test is the disk, so what happens during a job is no matter of luck.

use std::path::Path;
use std::time::Duration;

use pods_core::ca_restore::CaRestore;
use pods_core::command::{Command, CommandError, NoiseTarget, Outcome};
use pods_core::link::{End, Signal};
use pods_core::policy::audio::{AudioFact, Recorders};
use pods_core::policy::{CaRequest, Fact, MicFact, OpenId, SleepEdge};
use pods_proto::addr::BdAddr;
use pods_proto::noise::NoiseMode;
use pods_samples::{CONVERSATION_AWARENESS, NOISE, setting};
use pods_sys::l2cap::{Channel, Received};
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use super::super::{DeviceEvent, Driver, Input, queue};
use super::ca::{linked_driver, refuse_start};
use super::{HANG_LIMIT, device};
use crate::daemon::ca_restore_file::{Answer, Edits, LoadOutcome};

/// Longer than the 50 ms a suspension waits after its off write, so a wrong write would show.
const QUIET: Duration = Duration::from_millis(80);
const ON: u8 = 1;
const OFF: u8 = 2;
const UNTOUCHED: [u8; 0] = [];
const PACKET_MAX: usize = 64;

/// What happens during the save, how, and the CA values it writes itself.
type Way = (&'static str, fn(&mut Held), &'static [u8]);

/// A linked driver on its own turns, with the test at the pods' end and in the disk's place.
struct Held {
    driver: Driver,
    pods: Channel,
    inputs: mpsc::Receiver<Input>,
    jobs: mpsc::Receiver<Edits>,
    answers: mpsc::Sender<Answer>,
    source: OpenId,
}

impl Held {
    fn new(owed: &CaRestore, unread: bool) -> Self {
        // The real writer is replaced before its first job, so this path is never opened.
        let path = Path::new("/nonexistent/ca_restore.json");
        let (mut driver, pods) = linked_driver(path, LoadOutcome::Loaded(owed.clone()));
        let (jobs, answers) = driver.ca.hold(unread);
        let (_link, inputs) = queue();
        Self {
            driver,
            pods,
            inputs,
            jobs,
            answers,
            source: OpenId::default(),
        }
    }

    /// A recording that waits for the save of its restore record.
    async fn saving() -> Self {
        let mut held = Self::new(&CaRestore::default(), false);
        held.source = refuse_start(&mut held.driver);
        assert_eq!(held.job().await, edits(&[device()], &[]));
        held
    }

    /// Takes turns until the driver has had nothing to do for `QUIET`.
    async fn run(&mut self) {
        self.driver.advance_ca();
        while timeout(QUIET, self.driver.turn(&mut self.inputs))
            .await
            .is_ok()
        {}
    }

    /// The next job, which the driver hands over in its own turns.
    async fn job(&mut self) -> Edits {
        self.run().await;
        self.jobs.try_recv().unwrap()
    }

    async fn answer(&mut self, before: &CaRestore, saved: Result<&CaRestore, &str>) {
        let answer = Answer {
            before: Some(before.clone()),
            saved: saved.cloned().map_err(str::to_owned),
        };
        self.answers.send(answer).await.unwrap();
        self.run().await;
    }

    fn set_ca(&mut self, enabled: bool) -> oneshot::Receiver<Outcome> {
        self.command(Command::SetConversationalAwareness(enabled))
    }

    fn command(&mut self, command: Command) -> oneshot::Receiver<Outcome> {
        let (reply, answer) = oneshot::channel();
        self.driver.take(Input::Command { command, reply });
        answer
    }

    /// The CA values written since the last call, in order.
    fn ca_written(&self) -> Vec<u8> {
        let mut values = Vec::new();
        let mut buffer = [0; PACKET_MAX];
        while let Received::Sdu(len) = self.pods.try_recv(&mut buffer).unwrap() {
            let sent = &buffer[..len];
            values.extend(
                [ON, OFF]
                    .into_iter()
                    .find(|value| setting(CONVERSATION_AWARENESS, *value) == sent),
            );
        }
        values
    }

    fn owes(&self, device: BdAddr) -> bool {
        self.driver.policy.ca_restore_devices().contains(device)
    }
}

/// Channels need the runtime's reactor as well as its clock.
fn block_on_io<F: Future>(future: F) -> F::Output {
    let runtime = Builder::new_current_thread().enable_all().build();
    runtime.unwrap().block_on(future)
}

fn owing(devices: &[BdAddr]) -> CaRestore {
    let mut owed = CaRestore::default();
    for device in devices {
        owed.insert(*device);
    }
    owed
}

fn edits(owe: &[BdAddr], clear: &[BdAddr]) -> Edits {
    let mut edits = Edits::default();
    for device in owe {
        edits.owe(*device);
    }
    for device in clear {
        edits.clear(*device);
    }
    edits
}

#[test]
fn a_save_that_hangs_leaves_the_driver_reading_and_answering() {
    block_on_io(async {
        let mut held = Held::saving().await;
        held.pods.try_send(&setting(NOISE, 0x03)).unwrap();
        held.run().await;
        assert_eq!(
            held.driver.hub.state().noise_mode,
            NoiseMode::Transparency,
            "a report was not read during the save"
        );
        let noise = Command::SetNoise(NoiseTarget::Mode(NoiseMode::Anc));
        let answer = held.command(noise);
        held.run().await;
        assert_eq!(answer.await.unwrap(), Outcome::Sent);
        assert_eq!(held.ca_written(), UNTOUCHED);

        held.answer(&owing(&[]), Ok(&owing(&[device()]))).await;
        assert_eq!(held.ca_written(), [OFF]);
        assert!(held.owes(device()));
    });
}

#[test]
fn a_save_that_ends_after_its_reason_never_switches_ca_off() {
    let ways: [Way; 6] = [
        (
            "link drop",
            |held| held.driver.take(Input::Ended(End::Closed)),
            &[],
        ),
        (
            "device change",
            |held| {
                held.driver.take(Input::Device(DeviceEvent::Down(device())));
            },
            &[],
        ),
        ("user on", |held| drop(held.set_ca(true)), &[ON]),
        (
            "recorder gone",
            |held| {
                let gone = AudioFact::Recorders(Recorders::default());
                held.driver.observe(Fact::Audio(gone));
                held.driver
                    .observe(Fact::Mic(MicFact::Recording(held.source, false)));
            },
            &[],
        ),
        (
            "sleep",
            |held| held.driver.take(Input::Sleep(SleepEdge::Sleeping)),
            &[],
        ),
        (
            "stop",
            |held| held.driver.take(Input::Shutdown(oneshot::channel().0)),
            &[],
        ),
    ];
    for (what, end, written) in ways {
        block_on_io(async {
            let mut held = Held::saving().await;
            end(&mut held);
            held.run().await;
            held.answer(&owing(&[]), Ok(&owing(&[device()]))).await;
            let mut wire = held.ca_written();
            assert!(!held.owes(device()), "{what}");
            assert_eq!(held.jobs.try_recv().unwrap(), edits(&[], &[device()]));
            assert!(!held.driver.ca.settled(), "{what}");
            held.answer(&owing(&[device()]), Ok(&owing(&[]))).await;
            wire.extend(held.ca_written());
            assert_eq!(wire, written, "{what}");
            assert!(held.driver.ca.settled(), "{what}");
        });
    }
}

#[test]
fn a_users_off_during_the_save_replaces_the_suspension() {
    block_on_io(async {
        let mut held = Held::saving().await;
        let mut answer = held.set_ca(false);
        held.answer(&owing(&[]), Ok(&owing(&[device()]))).await;
        assert_eq!(held.ca_written(), UNTOUCHED);
        assert!(answer.try_recv().is_err());
        assert_eq!(held.jobs.try_recv().unwrap(), edits(&[], &[device()]));
        held.answer(&owing(&[device()]), Ok(&owing(&[]))).await;
        assert_eq!(answer.await.unwrap(), Outcome::Sent);
        assert_eq!(held.ca_written(), [OFF]);
        assert!(!held.owes(device()));
        assert!(!held.driver.hub.state().conversational_awareness);
    });
}

#[test]
fn an_off_waits_for_its_clear_and_a_later_on_waits_behind_it() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        let mut off = held.set_ca(false);
        let mut on = held.set_ca(true);
        assert_eq!(held.job().await, edits(&[], &[device()]));
        assert!(off.try_recv().is_err() && on.try_recv().is_err());
        assert_eq!(held.ca_written(), UNTOUCHED);

        held.answer(&owed, Ok(&owing(&[]))).await;
        assert_eq!(held.ca_written(), [OFF, ON]);
        assert_eq!(off.await.unwrap(), Outcome::Sent);
        assert_eq!(on.await.unwrap(), Outcome::Sent);
        assert!(held.driver.hub.state().conversational_awareness);
    });
}

#[test]
fn a_link_lost_during_the_clear_refuses_the_off_and_owes_the_restore_again() {
    for known in [true, false] {
        block_on_io(async {
            let disk = owing(&[device()]);
            let memory = if known { disk.clone() } else { owing(&[]) };
            let mut held = Held::new(&memory, false);
            let commands = [held.set_ca(false), held.set_ca(true)];
            assert_eq!(held.job().await, edits(&[], &[device()]));
            held.driver.take(Input::Ended(End::Closed));
            held.driver.advance_ca();
            for answer in commands {
                let refused = Outcome::Refused(CommandError::NotConnected);
                assert_eq!(timeout(HANG_LIMIT, answer).await.unwrap(), Ok(refused));
            }
            held.answer(&disk, Ok(&owing(&[]))).await;
            assert!(held.owes(device()));
            assert_eq!(held.jobs.try_recv().unwrap(), edits(&[device()], &[]));
            assert_eq!(held.ca_written(), UNTOUCHED);
        });
    }
}

#[test]
fn a_refused_clear_answers_the_off_and_sends_nothing() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        let answer = held.set_ca(false);
        assert_eq!(held.job().await, edits(&[], &[device()]));
        held.answer(&owed, Err("refused")).await;
        let refused = Outcome::Refused(CommandError::CaRestore);
        assert_eq!(answer.await.unwrap(), refused);
        assert!(held.owes(device()));
        assert_eq!(held.ca_written(), UNTOUCHED);
    });
}

#[test]
fn an_explicit_on_is_written_while_the_disk_still_hangs() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        let answer = held.set_ca(true);
        assert_eq!(held.job().await, edits(&[], &[device()]));
        assert_eq!(answer.await.unwrap(), Outcome::Sent);
        assert_eq!(held.ca_written(), [ON]);
        assert!(!held.driver.ca.settled());
    });
}

#[test]
fn a_suspension_soon_after_a_restore_is_not_undone_by_the_older_clear() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        held.driver.route_ca(CaRequest::Restore(device()));
        assert_eq!(held.job().await, edits(&[], &[device()]));
        assert_eq!(held.ca_written(), [ON]);
        refuse_start(&mut held.driver);
        held.answer(&owed, Ok(&owing(&[]))).await;
        assert_eq!(held.jobs.try_recv().unwrap(), edits(&[device()], &[]));
        assert_eq!(held.ca_written(), UNTOUCHED);
        held.answer(&owing(&[]), Ok(&owed)).await;
        assert_eq!(held.ca_written(), [OFF]);
        assert!(held.owes(device()));
        assert!(
            held.jobs.try_recv().is_err(),
            "the record was changed again"
        );
    });
}

#[test]
fn a_suspension_drops_the_refused_clear_that_waits_for_its_retry() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        held.driver.route_ca(CaRequest::Restore(device()));
        assert_eq!(held.job().await, edits(&[], &[device()]));
        held.answer(&owed, Err("refused")).await;
        assert!(!held.owes(device()));
        assert_eq!(held.ca_written(), [ON]);

        refuse_start(&mut held.driver);
        assert_eq!(held.job().await, edits(&[device()], &[]));
        held.answer(&owed, Ok(&owed)).await;
        assert_eq!(held.ca_written(), [OFF]);
        assert!(held.owes(device()), "the old clear ended the new debt");
        assert!(held.driver.ca.deadline().is_none());
    });
}

#[test]
fn a_stop_is_answered_only_after_the_restored_record_is_cleared() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        held.driver.route_ca(CaRequest::Restore(device()));
        held.driver.take(Input::Shutdown(oneshot::channel().0));
        assert_eq!(held.job().await, edits(&[], &[device()]));
        assert!(held.driver.exited().is_none(), "stopped during the clear");
        held.answer(&owed, Ok(&owing(&[]))).await;
        assert!(held.driver.exited().is_some());
    });
}

#[test]
fn a_record_first_read_with_the_link_up_restores_ca_and_keeps_it_shown_on() {
    block_on_io(async {
        let mut held = Held::new(&owing(&[]), true);
        let mut state = held.driver.hub.state();
        let up = Fact::Link(Signal::Up { device: device() });
        let off = Fact::Link(Signal::ConversationalAwarenessReported {
            enabled: false,
            admitted: true,
        });
        for fact in [up, off] {
            drop(held.driver.policy.step(&state, fact, Duration::ZERO));
        }
        held.driver.show_owed_ca(&mut state, device());
        assert_eq!(held.job().await, Edits::default());
        let owed = owing(&[device()]);
        held.answer(&owed, Ok(&owed)).await;
        assert_eq!(held.ca_written(), [ON]);
        assert!(held.driver.hub.state().conversational_awareness);
        assert_eq!(held.jobs.try_recv().unwrap(), edits(&[], &[device()]));
    });
}
