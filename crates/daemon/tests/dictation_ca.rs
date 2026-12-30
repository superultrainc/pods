//! Dictation mode and Conversation Awareness through the daemon binary.

#[cfg(test)]
#[expect(dead_code, reason = "each suite uses part of the shared support")]
mod support;

#[cfg(test)]
mod tests {
    use super::support;

    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use pods_core::ca_restore;
    use rustix::process::{Signal, kill_process};
    use serde_json::Value;

    use pods_core::policy::dictation::MODE_SETTLE_MS;
    use pods_proto::doap::{doap_mode_off, doap_mode_on};

    use pods_samples::{CONVERSATION_AWARENESS, setting};

    use support::dictation::{CAPTURE, Fixture, HOST_STOP};
    use support::recording::{assert_sounds, frames_at};
    use support::watch::Watch;
    use support::{HANG_LIMIT, pause, wait_for};

    const CA_ON: u8 = 1;
    const CA_OFF: u8 = 2;
    const CA_RESTORE_NAME: &str = "ca_restore.json";
    const MODE_SETTLE: Duration = Duration::from_millis(MODE_SETTLE_MS);

    fn refusing_fixture() -> Fixture {
        let fixture = Fixture::new();
        let pods = &fixture.device.pods;
        pods.refuse_while_ca_on(true);
        pods.set_setting(CONVERSATION_AWARENESS, CA_ON);
        fixture
            .rig
            .wait_status("CA on", |state| state["conversational_awareness"] == true);
        fixture
    }

    fn restore_file(fixture: &Fixture) -> PathBuf {
        fixture
            .rig
            .session()
            .state_file()
            .with_file_name(CA_RESTORE_NAME)
    }

    fn assert_owed(fixture: &Fixture) {
        let path = restore_file(fixture);
        let record = fs::read_to_string(&path).unwrap();
        assert!(
            ca_restore::parse(&record)
                .unwrap()
                .contains(fixture.device.address)
        );
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    fn wait_cleared(fixture: &Fixture) {
        let path = restore_file(fixture);
        wait_for("CA restore record removed", || {
            (!path.exists()).then_some(())
        });
    }

    fn heard(fixture: &Fixture, packet: &[u8], count: usize) -> Instant {
        fixture
            .device
            .pods
            .wait_heard(packet, count, HANG_LIMIT)
            .unwrap()
            .into_iter()
            .nth(count.saturating_sub(1))
            .unwrap()
            .at
    }

    fn ca(value: u8) -> Vec<u8> {
        setting(CONVERSATION_AWARENESS, value)
    }

    fn watch_ca_on(watch: &Watch, until: impl Fn(&Value) -> bool) {
        let started = Instant::now();
        loop {
            let state = watch
                .next(HANG_LIMIT.saturating_sub(started.elapsed()))
                .expect("the watched state reached the end condition")
                .state;
            if state["connected"] == true {
                assert_eq!(state["conversational_awareness"], true, "{state}");
                assert_eq!(state["ca_changes_total"], 0, "{state}");
            }
            if until(&state) {
                break;
            }
        }
    }

    #[test]
    fn aborted_40ms_dictation_holds_mode_off_for_90ms() {
        const ABORT_AFTER: Duration = Duration::from_millis(40);
        let fixture = Fixture::new();
        let listed = fixture.list(CAPTURE);
        let recorder = fixture.capture();
        let pods = &fixture.device.pods;
        let on = pods.wait_heard(&doap_mode_on(), 1, HANG_LIMIT).unwrap()[0].at;

        pause(ABORT_AFTER.saturating_sub(on.elapsed()));
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());

        let off = pods.wait_heard(&doap_mode_off(), 1, HANG_LIMIT).unwrap()[0].at;
        let held = off.duration_since(on);
        assert!(
            held >= Duration::from_millis(MODE_SETTLE_MS),
            "ModeOff followed Mode by {held:?}"
        );
        assert_eq!(pods.doap().starts(), 0);
        fixture.no_uplink();
        fixture.finish();
    }

    #[test]
    fn first_dictation_recovers_on_doap_and_restores_ca() {
        const CAPTURE_AFTER_STREAM: Duration = Duration::from_millis(300);
        let fixture = refusing_fixture();
        let watch = fixture.rig.watch();
        watch_ca_on(&watch, |state| state["connected"] == true);
        let listed = fixture.list(CAPTURE);
        let recorder = fixture.capture();
        let suspended = heard(&fixture, &ca(CA_OFF), 1);
        assert_owed(&fixture);
        assert!(heard(&fixture, &doap_mode_on(), 2) >= suspended);
        fixture.streaming(2);
        let before = usize::try_from(recorder.frames_on_disk()).unwrap();
        let extra = frames_at(CAPTURE_AFTER_STREAM, recorder.rate());
        recorder.wait_frames(before.saturating_add(extra), HANG_LIMIT);
        let status_path = fixture.rig.session().state_file();
        wait_for("the status file to show streaming", || {
            // Sample input: `{"mic_dictation":"streaming","conversational_awareness":true,"ca_changes_total":0}`.
            let state: Value = serde_json::from_slice(&fs::read(&status_path).ok()?).unwrap();
            if state["mic_dictation"] != "streaming" {
                return None;
            }
            assert_eq!(state["conversational_awareness"], true);
            assert_eq!(state["ca_changes_total"], 0);
            Some(())
        });
        watch_ca_on(&watch, |state| state["mic_dictation"] == "streaming");

        fixture.audio.remove_recorder(listed);
        let samples = recorder.finish();
        assert_sounds(&samples, " after the same-attempt DoAP retry");
        fixture.stopped(1);
        let off = heard(&fixture, &doap_mode_off(), 1);
        let restored = heard(&fixture, &ca(CA_ON), 1);
        assert!(restored.duration_since(off) >= MODE_SETTLE);
        wait_cleared(&fixture);
        watch_ca_on(&watch, |state| state["mic_dictation"] == "armed");
        fixture.no_uplink();
        fixture.finish();
    }

    #[test]
    fn sigkill_mid_dictation_restores_ca_on_restart_reconnect() {
        let mut fixture = refusing_fixture();
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        fixture.streaming(2);
        assert_owed(&fixture);

        kill_process(fixture.rig.daemon().pid(), Signal::KILL).unwrap();
        assert!(!fixture.rig.exited(HANG_LIMIT).success());
        drop(recorder.finish());
        fixture.audio.remove_recorder(listed);
        fixture.rig.link_down(&fixture.device);
        assert_owed(&fixture);
        fixture.rig.start();
        let watch = fixture.rig.watch();
        watch_ca_on(&watch, |state| state["connected"] == false);
        fixture.rig.link_up(&fixture.device);
        heard(&fixture, &ca(CA_ON), 1);
        wait_cleared(&fixture);
        fixture.rig.wait_filled();
        watch_ca_on(&watch, |state| {
            state["connected"] == true && state["device_name"] != ""
        });
        fixture.no_uplink();
        fixture.finish();
    }

    #[test]
    fn link_drop_mid_dictation_restores_ca_on_reconnect() {
        let fixture = refusing_fixture();
        let listed = fixture.list(CAPTURE);
        let recorder = fixture.capture();
        fixture.streaming(2);
        fixture.rig.close_channel(&fixture.device);
        assert_owed(&fixture);
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());

        fixture.rig.accept(&fixture.device);
        heard(&fixture, &ca(CA_ON), 1);
        wait_cleared(&fixture);
        fixture.rig.wait_filled();
        assert_eq!(fixture.rig.status()["conversational_awareness"], true);
        fixture.no_uplink();
        fixture.finish();
    }

    #[test]
    fn clean_sigterm_mid_dictation_restores_ca_before_exit() {
        let mut fixture = refusing_fixture();
        let _listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        fixture.streaming(2);
        assert_owed(&fixture);

        fixture.rig.term();
        let off = heard(&fixture, &doap_mode_off(), 1);
        let restored = heard(&fixture, &ca(CA_ON), 1);
        assert!(restored >= off);
        assert_eq!(fixture.device.pods.doap().stops(), [HOST_STOP]);
        assert!(fixture.rig.exited(HANG_LIMIT).success());
        let closed = fixture.device.pods.wait_closed(1, HANG_LIMIT).unwrap()[0];
        assert!(restored <= closed);
        assert!(!restore_file(&fixture).exists());
        fixture.no_uplink();
        drop(recorder.finish());
        fixture.finish();
    }

    #[test]
    fn user_disables_ca_mid_dictation_cancels_restore() {
        let fixture = refusing_fixture();
        let listed = fixture.list(CAPTURE);
        let recorder = fixture.capture();
        fixture.streaming(2);
        assert_owed(&fixture);

        let result = fixture
            .rig
            .client(&["set", "conversational_awareness", "false"]);
        assert!(result.status.success(), "{result:?}");
        assert!(!restore_file(&fixture).exists());
        heard(&fixture, &ca(CA_OFF), 2);
        let state = fixture.rig.status();
        assert_eq!(state["conversational_awareness"], false);
        assert_eq!(state["ca_changes_total"], 1);
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());
        fixture.stopped(1);
        assert!(
            fixture
                .device
                .pods
                .wait_heard(&ca(CA_ON), 1, MODE_SETTLE.saturating_mul(2))
                .is_err()
        );
        assert_eq!(fixture.rig.status()["conversational_awareness"], false);
        fixture.no_uplink();
        fixture.finish();
    }
}
