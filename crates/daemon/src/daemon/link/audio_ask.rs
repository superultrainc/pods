//! The ask for audio on the driver: one connect for a worn device whose card stayed missing.

use pods_core::link::Call;
use pods_core::state::State;
use pods_proto::addr::BdAddr;

use super::Driver;
use crate::daemon::log;

/// Read by the daemon tests, as `link: connect when worn` is.
const AUDIO_ASK_LINE: &str = "link: connect for audio";

impl Driver {
    /// The machine's connect for a worn device whose card stayed missing, once the policy finds it due; none while the daemon stops.
    pub(super) fn audio_ask(&mut self, next: &mut State) -> Option<(BdAddr, Call)> {
        if self.exit.is_some() || !self.policy.audio_ask_due(next) {
            return None;
        }
        let ask = self.machine.connect_for_audio(next)?;
        self.policy.audio_asked();
        log(AUDIO_ASK_LINE);
        Some(ask)
    }
}
