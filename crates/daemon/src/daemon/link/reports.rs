//! What the pods have reported so far: when the bar can show them, and what a repeated request still waits for.

use pods_core::link::{Action, Phase};
use pods_core::state::State;
use pods_proto::ear::EarReport;
use pods_proto::model::Model;
use pods_proto::packets::REQUEST_NOTIFICATIONS;

use crate::daemon::log;

/// A name, a model and one battery reading: what the bar shows first.
pub(super) fn populated(state: &State) -> bool {
    let batteries = state.batteries;
    let any_battery = [
        batteries.left,
        batteries.right,
        batteries.case,
        batteries.headset,
    ]
    .iter()
    .any(Option::is_some);
    !state.device_name.is_empty() && state.model != Model::Unknown && any_battery
}

/// Logs what an up link still waits for when the machine asks the pods for notifications again.
pub(super) fn log_asked_again(before: Phase, actions: &[Action], next: &State) {
    let asked = actions
        .iter()
        .any(|action| matches!(action, Action::Send(sdu) if *sdu == REQUEST_NOTIFICATIONS));
    if matches!(before, Phase::Up { .. }) && asked {
        log(&format!(
            "link: notifications asked again, still missing: {}",
            missing(next)
        ));
    }
}

/// What the pods have yet to send, as `battery report, name`; the request goes out again only without a battery report.
fn missing(state: &State) -> String {
    let mut missing = vec!["battery report"];
    let absent = [
        ("name", state.device_name.is_empty()),
        ("model number", state.model_number.is_empty()),
        ("ear", state.ear == EarReport::default()),
    ];
    for (name, empty) in absent {
        if empty {
            missing.push(name);
        }
    }
    missing.join(", ")
}
