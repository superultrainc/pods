//! Recovery after an unexpected drop while worn: its backoff, its cap and what cancels it.

use std::time::Duration;

use pods_proto::addr::BdAddr;

use super::super::WORN_DROP_BACKOFF_MS;
use super::{device, link_down, listening, out_of_ear, see_advert, up, worn_with_connection};
use crate::policy::{Fact, Policy};
use crate::state::State;

const DISCONNECTED: u8 = 0x00;
/// A connection the advert reports, to this host or another.
const CONNECTED: u8 = 0x04;
const FIRST_WAIT_MS: u64 = WORN_DROP_BACKOFF_MS[0];
const LAST_WAIT_MS: u64 = WORN_DROP_BACKOFF_MS[2];

fn drop_at(policy: &mut Policy, ms: u64) {
    policy.worn_drop(device(), Duration::from_millis(ms));
}

/// Whether a worn advert with `connection` dials at `ms`.
fn dials(policy: &mut Policy, state: &mut State, connection: u8, ms: u64) -> bool {
    see_advert(policy, state, worn_with_connection(connection), ms)
}

#[test]
fn a_worn_drop_reconnects_with_backoff_and_stops_after_three_attempts() {
    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    let mut now = 0;
    for wait in WORN_DROP_BACKOFF_MS {
        now += wait;
        assert!(!dials(&mut policy, &mut state, DISCONNECTED, now - 1));
        assert!(dials(&mut policy, &mut state, DISCONNECTED, now));
    }
    drop_at(&mut policy, now);
    now += LAST_WAIT_MS;
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, now));
    // A link that comes up gives the next drop every attempt again.
    drop(policy.step(&state, Fact::Link(up()), Duration::from_millis(now)));
    drop(policy.step(&state, Fact::Link(link_down()), Duration::from_millis(now)));
    drop_at(&mut policy, now);
    now += FIRST_WAIT_MS;
    assert!(dials(&mut policy, &mut state, DISCONNECTED, now));
}

#[test]
fn a_connection_that_fails_before_the_link_is_up_keeps_the_attempts_spent() {
    let (mut policy, mut state) = listening();
    let mut now = 0;
    for wait in WORN_DROP_BACKOFF_MS {
        // The hold until a late reason arrives, as the driver sets it.
        policy.manual_disconnect();
        drop_at(&mut policy, now);
        now += wait;
        assert!(!dials(&mut policy, &mut state, DISCONNECTED, now - 1));
        assert!(dials(&mut policy, &mut state, DISCONNECTED, now));
        assert!(!dials(&mut policy, &mut state, CONNECTED, now));
    }
    policy.manual_disconnect();
    drop_at(&mut policy, now);
    now += LAST_WAIT_MS;
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, now));
}

#[test]
fn a_due_attempt_the_link_refuses_is_asked_once_per_wait() {
    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    let mut asked = |ms| {
        let sighting = worn_with_connection(DISCONNECTED);
        policy
            .advert(&mut state, &sighting, None, Duration::from_millis(ms))
            .is_some()
    };
    assert!(asked(FIRST_WAIT_MS));
    assert!(!asked(FIRST_WAIT_MS + 1));
    assert!(!asked(2 * FIRST_WAIT_MS - 1));
    assert!(asked(2 * FIRST_WAIT_MS));
}

#[test]
fn buds_out_cancel_the_recovery_and_give_back_the_attempts() {
    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    assert!(dials(&mut policy, &mut state, DISCONNECTED, FIRST_WAIT_MS));
    let mut now = FIRST_WAIT_MS;
    assert!(!see_advert(&mut policy, &mut state, out_of_ear(false), now));
    now += LAST_WAIT_MS;
    // Worn again past the cooldown: the wear edge dials, and no recovery follows it.
    assert!(dials(&mut policy, &mut state, DISCONNECTED, now));
    now += LAST_WAIT_MS;
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, now));
    drop_at(&mut policy, now);
    now += FIRST_WAIT_MS;
    assert!(dials(&mut policy, &mut state, DISCONNECTED, now));
}

#[test]
fn another_host_or_a_manual_disconnect_cancels_the_recovery() {
    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    assert!(!dials(&mut policy, &mut state, CONNECTED, FIRST_WAIT_MS));
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, LAST_WAIT_MS));

    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    policy.manual_disconnect();
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, FIRST_WAIT_MS));
}

#[test]
fn unchanged_adverts_drive_recovery_from_the_clock_until_spent_or_interrupted() {
    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    // No post-drop advert yet: the clock does not dial absent pods.
    assert_eq!(policy.deadline(), None);
    assert_eq!(
        policy.worn_drop_due(&state, Duration::from_millis(FIRST_WAIT_MS)),
        None
    );

    // One early worn, disconnected advert confirms the state; no further adverts follow.
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, 500));
    // `Signal::Lost` clears `state.ear` at the end of grace; the confirmed advert still drives the clock.
    state.reset_device();
    let mut now = 0u64;
    for wait in WORN_DROP_BACKOFF_MS {
        now = now.saturating_add(wait);
        assert_eq!(policy.deadline(), Some(Duration::from_millis(now)));
        assert_eq!(
            policy.worn_drop_due(&state, Duration::from_millis(now.saturating_sub(1))),
            None
        );
        assert_eq!(
            policy.worn_drop_due(&state, Duration::from_millis(now)),
            Some(device())
        );
        policy.connect_attempted(Duration::from_millis(now));
    }
    assert_eq!(policy.deadline(), None);
    assert_eq!(
        policy.worn_drop_due(
            &state,
            Duration::from_millis(now.saturating_add(LAST_WAIT_MS))
        ),
        None
    );

    // A monitor interruption clears clock confirmation until a fresh advert arrives.
    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, 500));
    assert_eq!(
        policy.deadline(),
        Some(Duration::from_millis(FIRST_WAIT_MS))
    );
    drop(policy.step(
        &state,
        Fact::Monitor(super::super::MonitorFact::Interrupted),
        Duration::from_millis(1_000),
    ));
    assert_eq!(policy.deadline(), None);
    assert_eq!(
        policy.worn_drop_due(&state, Duration::from_millis(FIRST_WAIT_MS)),
        None
    );
}

#[test]
fn removing_the_device_cancels_the_recovery_and_gives_back_the_attempts() {
    let (mut policy, mut state) = listening();
    drop_at(&mut policy, 0);
    assert!(dials(&mut policy, &mut state, DISCONNECTED, FIRST_WAIT_MS));

    let other = BdAddr::from([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x02]);
    policy.cancel_recovery_for(other);
    let second_deadline = Duration::from_millis(FIRST_WAIT_MS + WORN_DROP_BACKOFF_MS[1]);
    assert_eq!(policy.deadline(), Some(second_deadline));

    policy.cancel_recovery_for(device());
    assert_eq!(policy.deadline(), None);
    assert_eq!(policy.worn_drop_due(&state, second_deadline), None);

    // Attempts reset on removal, so a later drop starts back at the first wait.
    let again = FIRST_WAIT_MS + WORN_DROP_BACKOFF_MS[1];
    drop_at(&mut policy, again);
    assert!(!dials(&mut policy, &mut state, DISCONNECTED, again + 500));
    assert_eq!(
        policy.deadline(),
        Some(Duration::from_millis(again + FIRST_WAIT_MS))
    );

    policy.cancel_recovery();
    assert_eq!(policy.deadline(), None);
    assert_eq!(
        policy.worn_drop_due(&state, Duration::from_millis(again + FIRST_WAIT_MS)),
        None
    );
}
