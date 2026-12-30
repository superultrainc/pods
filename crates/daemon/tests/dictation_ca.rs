//! Dictation mode and Conversation Awareness through the daemon binary.

#[cfg(test)]
#[expect(dead_code, reason = "each suite uses part of the shared support")]
mod support;

#[cfg(test)]
mod tests {
    use super::support;

    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use pods_core::ca_restore;
    use rustix::process::{Signal, kill_process};
    use serde_json::Value;

    use pods_core::policy::dictation::MODE_SETTLE_MS;
    use pods_proto::doap::{doap_mode_off, doap_mode_on};

    use pods_samples::{CONVERSATION_AWARENESS, setting};

    use support::dictation::{CAPTURE, Fixture, HOST_STOP, uplink};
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
    fn aborted_dictation_holds_mode_off_for_90ms() {
        let fixture = Fixture::new();
        let listed = fixture.list(CAPTURE);
        let recorder = fixture.capture();
        let pods = &fixture.device.pods;
        let on = pods.wait_heard(&doap_mode_on(), 1, HANG_LIMIT).unwrap()[0].at;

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
    fn returning_recorder_keeps_the_first_mode_and_captures_sound() {
        const RETURN_AT: Duration = Duration::from_millis(20);
        const END_AT: Duration = Duration::from_millis(245);
        let fixture = Fixture::new();
        let listed = fixture.list(CAPTURE);
        let recorder = fixture.capture();
        let on = heard(&fixture, &doap_mode_on(), 1);

        fixture.audio.remove_recorder(listed);
        support::dictation::status(&fixture.rig, "stopping");
        pause((on + RETURN_AT).saturating_duration_since(Instant::now()));
        let listed = fixture.list(CAPTURE);
        pause((on + END_AT).saturating_duration_since(Instant::now()));
        let ended = Instant::now();
        fixture.audio.remove_recorder(listed);
        let samples = recorder.finish();

        let pods = &fixture.device.pods;
        let early_off = pods
            .heard()
            .iter()
            .filter(|packet| packet.at < ended && packet.sdu == doap_mode_off())
            .count();
        let starts = pods.doap().starts();
        let mode_writes = fixture.mode_writes();
        assert_sounds(
            &samples,
            &format!(
                " with {starts} STARTs, {mode_writes} Mode writes, {early_off} early ModeOff writes"
            ),
        );
        assert_eq!((starts, mode_writes, early_off), (1, 1, 0));
        fixture.stopped(1);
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
        // Pro 3 never echoes the off write, so the test sends the echo other firmware may.
        fixture
            .device
            .pods
            .set_setting(CONVERSATION_AWARENESS, CA_OFF);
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
    fn an_unwritable_record_leaves_ca_alone_and_takes_the_uplink() {
        let mut fixture = refusing_fixture();
        symlink("absent", restore_file(&fixture)).unwrap();
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        uplink(&fixture);
        let log = fixture.rig.daemon().log();
        assert!(log.contains("ca restore: cannot write"), "{log}");
        let pods = &fixture.device.pods;
        assert_eq!(pods.doap().starts(), 2);
        for value in [CA_OFF, CA_ON] {
            let written = pods.wait_heard(&ca(value), 1, MODE_SETTLE.saturating_mul(2));
            assert!(written.is_err(), "CA {value} was written with no record");
        }
        assert_eq!(fixture.rig.status()["conversational_awareness"], true);
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());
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
    fn sleep_mid_dictation_restores_ca_before_releasing_the_delay_lock() {
        let mut fixture = refusing_fixture();
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        fixture.streaming(2);
        assert_owed(&fixture);

        support::sleep::sleep(&mut fixture.rig);
        let off = heard(&fixture, &doap_mode_off(), 1);
        let restored = heard(&fixture, &ca(CA_ON), 1);
        assert!(restored >= off);
        assert!(restored <= support::sleep::inhibitor_closed(&fixture.rig, 0));
        assert!(!restore_file(&fixture).exists());
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());
        fixture.no_uplink();
        fixture.finish();
    }

    #[test]
    fn a_user_write_of_either_value_mid_dictation_cancels_the_restore() {
        // The off case follows the suspension's own off write, the on case is the first on write.
        for (word, enabled, value, count) in [("false", false, CA_OFF, 2), ("true", true, CA_ON, 1)]
        {
            let fixture = refusing_fixture();
            let listed = fixture.list(CAPTURE);
            let recorder = fixture.capture();
            fixture.streaming(2);
            assert_owed(&fixture);

            let result = fixture
                .rig
                .client(&["set", "conversational_awareness", word]);
            assert!(result.status.success(), "{result:?}");
            assert!(!restore_file(&fixture).exists());
            heard(&fixture, &ca(value), count);
            let state = fixture.rig.status();
            assert_eq!(state["conversational_awareness"], enabled);
            assert_eq!(state["ca_changes_total"], 1);
            fixture.audio.remove_recorder(listed);
            drop(recorder.finish());
            fixture.stopped(1);
            let restored = usize::from(enabled).saturating_add(1);
            let wait = MODE_SETTLE.saturating_mul(2);
            let pods = &fixture.device.pods;
            assert!(pods.wait_heard(&ca(CA_ON), restored, wait).is_err());
            assert_eq!(fixture.rig.status()["conversational_awareness"], enabled);
            fixture.no_uplink();
            fixture.finish();
        }
    }

    #[test]
    fn explicit_ca_off_requires_a_durable_clear_before_success() {
        const NO_RESTORE_WAIT: Duration = Duration::from_millis(1_100);
        let mut fixture = refusing_fixture();
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        fixture.streaming(2);
        assert_owed(&fixture);

        let path = restore_file(&fixture);
        let directory = path.parent().unwrap();
        let root = fixture.rig.session().dir.path();
        assert!(root.is_absolute());
        assert_eq!(directory, root.join("state/pods"));
        let original = fs::metadata(directory).unwrap().permissions();
        let args = ["set", "conversational_awareness", "false"];
        fs::set_permissions(directory, fs::Permissions::from_mode(0o500)).unwrap();
        let denied = fixture.rig.client(&args);
        fs::set_permissions(directory, original).unwrap();
        assert_owed(&fixture);
        assert!(
            !denied.status.success(),
            "pods set acknowledged stale CA debt: {denied:?}"
        );
        let error = String::from_utf8_lossy(&denied.stderr);
        assert!(error.contains("CA restore"), "{error}");
        let pods = &fixture.device.pods;
        assert!(pods.wait_heard(&ca(CA_OFF), 2, MODE_SETTLE).is_err());
        let state = fixture.rig.status();
        assert_eq!(state["conversational_awareness"], true);
        assert_eq!(state["ca_changes_total"], 0);

        let accepted = fixture.rig.client(&args);
        assert!(accepted.status.success(), "{accepted:?}");
        assert!(!path.exists());
        heard(&fixture, &ca(CA_OFF), 2);
        let state = fixture.rig.status();
        assert_eq!(state["conversational_awareness"], false);
        assert_eq!(state["ca_changes_total"], 1);

        kill_process(fixture.rig.daemon().pid(), Signal::KILL).unwrap();
        assert!(!fixture.rig.exited(HANG_LIMIT).success());
        drop(recorder.finish());
        fixture.audio.remove_recorder(listed);
        fixture.rig.link_down(&fixture.device);
        fixture.rig.start();
        assert!(!path.exists());
        fixture.rig.link_up(&fixture.device);
        let state = fixture.rig.wait_filled();
        assert_eq!(state["conversational_awareness"], false);
        assert!(pods.wait_heard(&ca(CA_ON), 1, NO_RESTORE_WAIT).is_err());
        fixture.no_uplink();
        fixture.finish();
    }

    #[test]
    fn a_disk_only_record_must_clear_and_sync_before_an_explicit_off_succeeds() {
        let fixture = refusing_fixture();
        let path = restore_file(&fixture);
        let directory = path.parent().unwrap();
        let root = fixture.rig.session().dir.path();
        assert!(root.is_absolute());
        assert_eq!(directory, root.join("state/pods"));
        let original = fs::metadata(directory).unwrap().permissions();
        // Write and search permit the rename and the unlink, while the directory sync requires read.
        fs::set_permissions(directory, fs::Permissions::from_mode(0o300)).unwrap();
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        uplink(&fixture);
        assert_owed(&fixture);

        let args = ["set", "conversational_awareness", "false"];
        let refused = [(); 2].map(|()| fixture.rig.client(&args));
        let removed = !path.exists();
        fs::set_permissions(directory, original).unwrap();
        assert!(removed);
        for denied in refused {
            let error = String::from_utf8_lossy(&denied.stderr);
            assert!(!denied.status.success(), "{denied:?}");
            assert!(error.contains("CA restore"), "{error}");
        }
        let pods = &fixture.device.pods;
        assert!(pods.wait_heard(&ca(CA_OFF), 1, MODE_SETTLE).is_err());

        let accepted = fixture.rig.client(&args);
        assert!(accepted.status.success(), "{accepted:?}");
        heard(&fixture, &ca(CA_OFF), 1);
        assert!(!path.exists());
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());
        fixture.finish();
    }
}
