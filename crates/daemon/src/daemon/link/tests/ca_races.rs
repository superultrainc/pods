//! CA record jobs that end late: the test is the disk, so what happens during a job is no matter of luck.

use std::future::poll_fn;
use std::path::Path;
use std::task::Poll;
use std::time::Duration;

use pods_core::ca_restore::CaRestore;
use pods_core::command::{Command, CommandError, NoiseTarget, Outcome};
use pods_core::link::{End, Event, Signal};
use pods_core::policy::audio::{AudioFact, Recorders};
use pods_core::policy::dictation::CA_SAVE_WAIT_MS;
use pods_core::policy::{CaRequest, Fact, MicFact, OpenId, SleepEdge};
use pods_proto::addr::BdAddr;
use pods_proto::doap::doap_mode_on;
use pods_proto::noise::NoiseMode;
use pods_samples::{CONVERSATION_AWARENESS, NOISE, setting};
use pods_sys::l2cap::{Channel, Received};
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

use super::super::{DeviceEvent, Driver, Input, STOP_WAIT_MS, queue, stop};
use super::ca::{linked_driver, refuse_start};
use super::driver::spin;
use super::{HANG_LIMIT, device};
use crate::daemon::both;
use crate::daemon::ca_restore_file::{Answer, Edits, FILE_NAME, LoadOutcome, read, save};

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

    /// Every packet written since the last call, in order.
    fn written(&self) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        let mut buffer = [0; PACKET_MAX];
        while let Received::Sdu(len) = self.pods.try_recv(&mut buffer).unwrap() {
            packets.push(buffer[..len].to_vec());
        }
        packets
    }

    /// The CA values written since the last call, in order.
    fn ca_written(&self) -> Vec<u8> {
        let value_of = |sent: Vec<u8>| {
            [ON, OFF]
                .into_iter()
                .find(|value| setting(CONVERSATION_AWARENESS, *value) == sent)
        };
        self.written().into_iter().filter_map(value_of).collect()
    }

    fn recorder_leaves(&mut self) {
        let gone = AudioFact::Recorders(Recorders::default());
        self.driver.observe(Fact::Audio(gone));
        self.driver
            .observe(Fact::Mic(MicFact::Recording(self.source, false)));
    }

    fn suspend_wanted(&self) -> bool {
        let now = self.driver.started.elapsed();
        self.driver.policy.ca_suspend_wanted(device(), now)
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

fn other_pair(last: u8) -> BdAddr {
    BdAddr::from([2, 0, 0, 0, 0, last])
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
        ("recorder gone", Held::recorder_leaves, &[]),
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
fn a_stop_ends_only_after_the_restored_record_is_cleared() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        held.driver.route_ca(CaRequest::Restore(device()));
        held.driver.take(Input::Shutdown(oneshot::channel().0));
        assert_eq!(held.job().await, edits(&[], &[device()]));
        assert!(!held.driver.exited(), "stopped during the clear");
        held.answer(&owed, Ok(&owing(&[]))).await;
        assert!(held.driver.exited());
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

#[test]
fn a_save_that_is_ready_with_its_deadline_passed_leaves_ca_on_and_the_retry_goes_out() {
    for timer_first in [false, true] {
        block_on_io(async {
            let mut held = Held::saving().await;
            let wait = Duration::from_millis(CA_SAVE_WAIT_MS);
            held.driver.started = held.driver.started.checked_sub(wait).unwrap();
            if timer_first {
                held.driver.turn(&mut held.inputs).await;
            }
            held.answer(&owing(&[]), Ok(&owing(&[device()]))).await;
            assert_eq!(held.written(), [doap_mode_on()], "{timer_first}");
            assert_eq!(held.jobs.try_recv().unwrap(), edits(&[], &[device()]));
            held.answer(&owing(&[device()]), Ok(&owing(&[]))).await;
            assert!(held.driver.ca.settled() && !held.owes(device()));
            assert_eq!(held.ca_written(), UNTOUCHED, "{timer_first}");
        });
    }
}

#[test]
fn a_suspension_given_up_while_it_is_queued_never_reaches_the_disk() {
    block_on_io(async {
        let mut held = Held::new(&owing(&[]), false);
        let [second, third] = [2, 3].map(other_pair);
        held.driver.route_ca(CaRequest::Clear(second));
        assert_eq!(held.job().await, edits(&[], &[second]));
        held.source = refuse_start(&mut held.driver);
        held.driver.route_ca(CaRequest::Clear(third));
        held.driver.advance_ca();
        held.driver.packet(&setting(CONVERSATION_AWARENESS, OFF));
        assert!(!held.suspend_wanted());

        held.answer(&owing(&[]), Ok(&owing(&[]))).await;
        assert_eq!(held.jobs.try_recv().unwrap(), edits(&[], &[third]));
        held.answer(&owing(&[]), Ok(&owing(&[]))).await;
        assert!(held.jobs.try_recv().is_err(), "the disk was asked again");
        assert!(held.driver.ca.settled());
        assert_eq!(held.ca_written(), UNTOUCHED);
    });
}

#[test]
fn a_suspension_given_up_while_it_is_queued_leaves_the_older_clear_due() {
    block_on_io(async {
        let owed = owing(&[device()]);
        let mut held = Held::new(&owed, false);
        held.driver.route_ca(CaRequest::Restore(device()));
        assert_eq!(held.job().await, edits(&[], &[device()]));
        held.source = refuse_start(&mut held.driver);
        held.driver.advance_ca();
        held.recorder_leaves();
        held.answer(&owed, Err("refused")).await;
        assert!(held.jobs.try_recv().is_err(), "tried before the pause");

        held.driver.ca.retry_now();
        assert_eq!(held.job().await, edits(&[], &[device()]));
        assert_eq!(held.ca_written(), [ON]);
    });
}

#[test]
fn a_refused_off_ends_the_suspension_queued_behind_it() {
    block_on_io(async {
        let second = other_pair(2);
        let mut held = Held::new(&owing(&[]), false);
        held.driver.route_ca(CaRequest::Clear(second));
        assert_eq!(held.job().await, edits(&[], &[second]));
        refuse_start(&mut held.driver);
        let answer = held.set_ca(false);
        held.answer(&owing(&[]), Ok(&owing(&[]))).await;
        assert_eq!(held.jobs.try_recv().unwrap(), edits(&[], &[device()]));
        held.answer(&owing(&[]), Err("refused")).await;
        let refused = Outcome::Refused(CommandError::CaRestore);
        assert_eq!(answer.await.unwrap(), refused);
        assert!(!held.suspend_wanted());
        assert!(held.jobs.try_recv().is_err(), "a given up save was started");
        assert_eq!(held.ca_written(), UNTOUCHED);
    });
}

#[test]
fn a_stop_tries_the_clear_after_a_refused_save_once_and_then_ends() {
    block_on_io(async {
        let mut held = Held::saving().await;
        held.driver.take(Input::Shutdown(oneshot::channel().0));
        held.driver.step(Event::Shutdown);
        let refuse = || Answer {
            before: Some(owing(&[device()])),
            saved: Err("refused".to_owned()),
        };
        let disk = async {
            held.answers.send(refuse()).await.unwrap();
            assert_eq!(held.jobs.recv().await, Some(edits(&[], &[device()])));
            held.answers.send(refuse()).await.unwrap();
        };
        let closed = both(held.driver.close_ca_record(), disk);
        timeout(HANG_LIMIT, closed).await.unwrap();
        assert!(held.jobs.try_recv().is_err(), "tried again without a pause");
        assert_eq!(held.ca_written(), UNTOUCHED);
    });
}

#[test]
fn audit_r6_failure_before_deadline() {
    let cleared = Ok(owing(&[]));
    for retried in [cleared, Err("directory sync failed again".to_owned())] {
        block_on_io(async {
            let mut held = Held::saving().await;
            let (link, inputs) = queue();
            let (taken, answer) = oneshot::channel();
            link.send(Input::Shutdown(taken)).await.unwrap();
            let running = tokio::spawn(held.driver.run(inputs));
            // Far less than the exit's own 2 s.
            let told = timeout(Duration::from_secs(1), answer).await;
            told.expect("the stop was not told at once").unwrap();
            tokio::time::sleep(QUIET).await;
            assert!(!running.is_finished(), "ended with the save unanswered");

            let failed = Answer {
                before: Some(owing(&[])),
                saved: Err("directory sync failed after rename".to_owned()),
            };
            held.answers.send(failed).await.unwrap();
            let clear = timeout(HANG_LIMIT, held.jobs.recv()).await.unwrap();
            assert_eq!(clear, Some(edits(&[], &[device()])));
            let second = Answer {
                before: Some(owing(&[device()])),
                saved: retried,
            };
            held.answers.send(second).await.unwrap();
            timeout(HANG_LIMIT, running).await.unwrap().unwrap();
            assert!(held.jobs.try_recv().is_err(), "tried more than once");
        });
    }
}

/// More than `STOP_WAIT_MS` has over the driver's own exit, so an exit begun this late ends past the stop's bound.
const LATE: Duration = Duration::from_millis(750);

/// Runs `begin` with the disk held, stops the driver `late`, frees the disk past the stop's bound and reads what is left.
fn stop_on_a_slow_disk(before: &CaRestore, late: Duration, begin: fn(&mut Driver)) -> CaRestore {
    let sandbox = tempfile::tempdir().unwrap();
    let path = sandbox.path().join(FILE_NAME);
    save(&path, before).unwrap();
    // One blocking thread, so the record's job waits for as long as the test holds it.
    let runtime = Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let (mut driver, _pods) = linked_driver(&path, LoadOutcome::Loaded(before.clone()));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let disk = tokio::task::spawn_blocking(move || held.recv_timeout(HANG_LIMIT));
        begin(&mut driver);
        assert!(driver.ca.in_flight());

        let (link, inputs) = queue();
        let running = tokio::spawn(driver.run(inputs));
        tokio::task::yield_now().await;
        let mut stopping = std::pin::pin!(stop(&link, running));
        let asked = poll_fn(|context| Poll::Ready(stopping.as_mut().poll(context))).await;
        assert!(asked.is_pending());
        assert!(link.capacity() < link.max_capacity(), "nothing queued");
        // Holds the runtime's only thread, so the driver cannot take the stop yet.
        spin(late);
        let past_the_bound = Duration::from_millis(STOP_WAIT_MS).saturating_add(QUIET);
        let early = timeout(past_the_bound, stopping.as_mut()).await;
        assert!(early.is_err(), "stopped with the record unfinished");
        release.send(()).unwrap();
        timeout(HANG_LIMIT, stopping).await.unwrap();
        disk.await.unwrap().unwrap();
        // Read before the runtime ends, which would wait for a job nobody owned.
        read(&path).unwrap()
    })
}

/// The CA values a fresh driver writes when the pair comes back on `owed` with its switch off.
fn written_on_reconnect(owed: &CaRestore) -> Vec<u8> {
    block_on_io(async {
        let mut held = Held::new(owed, false);
        let mut state = held.driver.hub.state();
        held.driver.show_owed_ca(&mut state, device());
        held.driver.hub.publish(state);
        let up = Signal::Up { device: device() };
        held.driver.observe(Fact::Link(up));
        held.driver.packet(&setting(CONVERSATION_AWARENESS, OFF));
        held.ca_written()
    })
}

fn stop_after_a_cancelled_save(late: Duration) {
    let after = stop_on_a_slow_disk(&owing(&[]), late, |driver| {
        refuse_start(driver);
        driver.advance_ca();
        driver.packet(&setting(CONVERSATION_AWARENESS, OFF));
    });
    assert_eq!(after, owing(&[]));
    assert_eq!(written_on_reconnect(&after), UNTOUCHED);
}

fn stop_after_a_refused_off(late: Duration) {
    let owed = owing(&[device()]);
    let after = stop_on_a_slow_disk(&owed, late, |driver| {
        let (reply, mut answer) = oneshot::channel();
        let command = Command::SetConversationalAwareness(false);
        driver.take(Input::Command { command, reply });
        driver.advance_ca();
        driver.take(Input::Ended(End::Closed));
        driver.advance_ca();
        let refused = Outcome::Refused(CommandError::NotConnected);
        assert_eq!(answer.try_recv().unwrap(), refused);
    });
    assert_eq!(after, owed);
    assert_eq!(written_on_reconnect(&after), [ON]);
}

#[test]
fn a_stop_clears_a_save_its_recording_gave_up_and_the_reconnect_leaves_ca_off() {
    stop_after_a_cancelled_save(Duration::ZERO);
}

#[test]
fn audit_r6_delayed_shutdown_cancelled() {
    stop_after_a_cancelled_save(LATE);
}

#[test]
fn a_stop_puts_back_the_debt_of_an_off_that_never_left_and_the_reconnect_restores_ca() {
    stop_after_a_refused_off(Duration::ZERO);
}

#[test]
fn audit_r6_delayed_shutdown_refused() {
    stop_after_a_refused_off(LATE);
}
