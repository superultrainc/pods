//! Dictation sends and CA cleanup on the driver's paused clock.

use std::path::Path;
use std::time::Duration;

use pods_core::ca_restore::CaRestore;
use pods_core::link::REPORT_HOLD_MS;
use pods_core::policy::audio::{AudioFact, Recorders};
use pods_core::policy::dictation::MODE_SETTLE_MS;
use pods_core::policy::{DictationFact, Fact, MicFact, OpenId, SleepEdge};
use pods_core::state::MicDictation;
use pods_proto::control::{ControlCommand, ControlId};
use pods_proto::doap::{STOP_REASON_UNSOLICITED, doap_mode_off, doap_mode_on};
use pods_samples::{CONVERSATION_AWARENESS, setting};
use pods_sys::l2cap::{Channel, Received};
use rustix::io::{Errno, read};
use tokio::net::unix::pipe;
use tokio::sync::mpsc;
use tokio::time::{advance, timeout};

use super::super::{Driver, Input, queue};
use super::ca::{armed, linked_driver};
use super::{HANG_LIMIT, device, paused_runtime};
use crate::daemon::ca_restore_file::{Answer, Edits, LoadOutcome};
use crate::daemon::sleep::Inhibitor;

const MODE_SETTLE: Duration = Duration::from_millis(90);
const REPORT_HOLD: Duration = Duration::from_millis(3000);
const ONE_MS: Duration = Duration::from_millis(1);
const PACKET_SIZE: usize = 64;

struct Recording {
    driver: Driver,
    peer: Channel,
    source: OpenId,
}

impl Recording {
    async fn start() -> Self {
        // The held writer replaces this record before any job can use its path.
        let path = Path::new("/nonexistent/ca_restore.json");
        let loaded = LoadOutcome::Loaded(CaRestore::default());
        let (mut driver, peer) = linked_driver(path, loaded);
        let source = armed(&mut driver);
        // Leave room before Mode for an incorrectly backdated send stamp.
        advance(MODE_SETTLE).await;
        driver.take(Input::Mic(MicFact::Up(source)));
        driver.take(Input::Audio(AudioFact::Recorders(Recorders {
            dictation: 1,
            other: 0,
        })));
        driver.take(Input::Mic(MicFact::Recording(source, true)));
        let recording = Self {
            driver,
            peer,
            source,
        };
        recording.expect_write(&doap_mode_on());
        recording
    }

    async fn suspend_ca(&mut self) -> HeldRecord {
        let (jobs, answers) = self.driver.ca.hold(false);
        let mut record = HeldRecord {
            jobs,
            answers,
            saved: CaRestore::default(),
        };
        self.tick_after(MODE_SETTLE).await;
        self.driver.observe(Fact::Dictation(DictationFact::Refused {
            reason: STOP_REASON_UNSOLICITED,
        }));
        self.driver.advance_ca();
        let mut owed = CaRestore::default();
        owed.insert(device());
        assert_eq!(record.complete(&mut self.driver).await, owed);
        self.expect_write(&ca_write(false));

        self.turn().await;
        self.expect_write(&doap_mode_on());
        self.tick_after(MODE_SETTLE).await;
        self.driver
            .observe(Fact::Dictation(DictationFact::Answered));
        assert_eq!(
            self.driver.hub.state().mic_dictation,
            MicDictation::Streaming
        );
        record
    }

    async fn turn(&mut self) {
        let (_inputs, mut received) = queue();
        timeout(HANG_LIMIT, self.driver.turn(&mut received))
            .await
            .expect("driver turn");
    }

    async fn tick_after(&mut self, delay: Duration) {
        advance(delay).await;
        self.driver.tick();
    }

    fn leave(&mut self) {
        self.driver
            .take(Input::Audio(AudioFact::Recorders(Recorders::default())));
        self.driver
            .take(Input::Mic(MicFact::Recording(self.source, false)));
    }

    fn stop_answer(&mut self) {
        self.driver.observe(Fact::Dictation(DictationFact::Ended));
        self.expect_write(&doap_mode_off());
    }

    fn expect_write(&self, expected: &[u8]) {
        let mut packet = [0; PACKET_SIZE];
        assert_eq!(
            self.peer.try_recv(&mut packet).unwrap(),
            Received::Sdu(expected.len()),
            "expected {expected:02x?}"
        );
        assert_eq!(&packet[..expected.len()], expected);
    }

    fn expect_quiet(&self) {
        let mut packet = [0; PACKET_SIZE];
        let read = self.peer.try_recv(&mut packet).unwrap();
        assert_eq!(read, Received::TimedOut, "early write: {packet:02x?}");
    }
}

struct HeldRecord {
    jobs: mpsc::Receiver<Edits>,
    answers: mpsc::Sender<Answer>,
    saved: CaRestore,
}

impl HeldRecord {
    async fn complete(&mut self, driver: &mut Driver) -> CaRestore {
        let edits = self.jobs.try_recv().expect("CA record job in flight");
        self.answer(driver, edits).await
    }

    async fn answer(&mut self, driver: &mut Driver, edits: Edits) -> CaRestore {
        let before = self.saved.clone();
        edits.apply(&mut self.saved);
        self.answers
            .try_send(Answer {
                before: Some(before),
                saved: Ok(self.saved.clone()),
            })
            .unwrap();
        let (_inputs, mut received) = queue();
        driver.turn(&mut received).await;
        self.saved.clone()
    }
}

fn ca_write(enabled: bool) -> Vec<u8> {
    ControlCommand::switch(ControlId::CONVERSATIONAL_AWARENESS, enabled).encode()
}

#[test]
fn aborted_dictation_waits_exactly_one_mode_settle() {
    paused_runtime().block_on(async {
        assert_eq!(MODE_SETTLE.as_millis(), u128::from(MODE_SETTLE_MS));
        let mut recording = Recording::start().await;
        recording.leave();
        recording.expect_quiet();
        recording
            .tick_after(MODE_SETTLE.saturating_sub(ONE_MS))
            .await;
        recording.expect_quiet();
        recording.tick_after(ONE_MS).await;
        recording.expect_write(&doap_mode_off());
    });
}

#[test]
fn ca_restore_waits_exactly_one_mode_settle_after_mode_off() {
    paused_runtime().block_on(async {
        let mut recording = Recording::start().await;
        let _record = recording.suspend_ca().await;
        recording.leave();
        recording.stop_answer();
        recording.expect_quiet();
        recording
            .tick_after(MODE_SETTLE.saturating_sub(ONE_MS))
            .await;
        recording.expect_quiet();
        recording.tick_after(ONE_MS).await;
        recording.expect_write(&ca_write(true));
    });
}

#[test]
fn ca_restore_holds_off_reports_for_exactly_the_report_hold() {
    paused_runtime().block_on(async {
        assert_eq!(REPORT_HOLD.as_millis(), u128::from(REPORT_HOLD_MS));
        let mut recording = Recording::start().await;
        let _record = recording.suspend_ca().await;
        recording.leave();
        recording.stop_answer();
        recording.turn().await;
        recording.expect_write(&ca_write(true));

        recording.driver.packet(&setting(CONVERSATION_AWARENESS, 2));
        recording
            .tick_after(REPORT_HOLD.saturating_sub(ONE_MS))
            .await;
        assert!(recording.driver.hub.state().conversational_awareness);
        recording.tick_after(ONE_MS).await;
        assert!(!recording.driver.hub.state().conversational_awareness);
    });
}

#[test]
fn sleep_holds_the_inhibitor_until_the_ca_clear_is_answered() {
    paused_runtime().block_on(async {
        let mut recording = Recording::start().await;
        let mut record = recording.suspend_ca().await;
        let (lock, logind) = pipe::pipe().unwrap();
        let lock = lock.into_nonblocking_fd().unwrap();
        recording.driver.dictation_inhibitor = Some(Inhibitor::Resolved {
            _lock: Some(lock.into()),
        });

        recording.driver.take(Input::Sleep(SleepEdge::Sleeping));
        recording.stop_answer();
        recording.expect_write(&ca_write(true));
        recording.driver.advance_ca();
        let clear = record.jobs.try_recv().expect("CA restore clear in flight");
        assert!(clear.clears(device()));
        assert!(recording.driver.ca.in_flight());
        let (inputs, mut received) = queue();
        inputs
            .try_send(Input::Audio(AudioFact::Recorders(Recorders::default())))
            .unwrap();
        recording.driver.turn(&mut received).await;
        assert!(recording.driver.ca.in_flight());

        let mut byte = [0];
        // Read the pipe directly so reactor readiness cannot hide an early close.
        assert_eq!(
            read(&logind, &mut byte),
            Err(Errno::AGAIN),
            "inhibitor closed before clear"
        );

        assert!(record.answer(&mut recording.driver, clear).await.is_empty());
        assert!(recording.driver.ca.settled());
        assert_eq!(
            read(&logind, &mut byte).expect("inhibitor still held after clear"),
            0
        );
    });
}
