//! Dictation mode and Conversation Awareness through the daemon binary.

#[cfg(test)]
#[expect(dead_code, reason = "each suite uses part of the shared support")]
mod support;

#[cfg(test)]
mod tests {
    mod dictation_ca_pairs;
    mod dictation_ca_reports;

    use super::support;

    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use pods_core::ca_restore::{self, CaRestore};
    use pods_fake::Profile;
    use pods_proto::addr::BdAddr;
    use rustix::process::{Signal, kill_process};
    use serde_json::Value;

    use pods_core::policy::dictation::MODE_SETTLE_MS;
    use pods_proto::doap::{doap_mode_off, doap_mode_on};

    use pods_samples::{CONVERSATION_AWARENESS, setting};

    use support::dictation::{CAPTURE, Fixture, HOST_STOP, uplink};
    use support::pipewire::wait_node;
    use support::recording::{assert_sounds, frames_at};
    use support::rig::Device;
    use support::uplink::wait_mic;
    use support::watch::Watch;
    use support::{HANG_LIMIT, pause, wait_for};

    const CA_ON: u8 = 1;
    const CA_OFF: u8 = 2;
    const CA_RESTORE_NAME: &str = "ca_restore.json";
    const OWNER_FILE: u32 = 0o600;
    const UNREADABLE: u32 = 0o000;
    const READ_AND_SEARCH: u32 = 0o500;
    /// Renames and removals succeed here, while opening the directory to sync it fails.
    const WRITE_AND_SEARCH: u32 = 0o300;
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

    /// The state directory inside this fixture's own temporary session, the only one whose mode a test changes.
    fn state_directory(fixture: &Fixture) -> PathBuf {
        let root = fixture.rig.session().dir.path();
        assert!(root.is_absolute());
        let directory = root.join("state/pods");
        assert_eq!(restore_file(fixture).parent(), Some(directory.as_path()));
        directory
    }

    /// Leaves the state directory at `mode` and gives the permissions to put back.
    fn deny(fixture: &Fixture, mode: u32) -> fs::Permissions {
        let directory = state_directory(fixture);
        let original = fs::metadata(&directory).unwrap().permissions();
        fs::set_permissions(&directory, fs::Permissions::from_mode(mode)).unwrap();
        original
    }

    fn write_owed(fixture: &Fixture, devices: &[BdAddr]) {
        let mut record = CaRestore::default();
        for device in devices {
            record.insert(*device);
        }
        let path = restore_file(fixture);
        fs::write(&path, ca_restore::render(&record)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(OWNER_FILE)).unwrap();
    }

    fn owed(fixture: &Fixture) -> Vec<BdAddr> {
        let record = fs::read_to_string(restore_file(fixture)).unwrap_or_default();
        ca_restore::parse(&record)
            .map_or_else(|_absent| Vec::new(), |owed| owed.devices().collect())
    }

    fn wait_owed(fixture: &Fixture, devices: &[BdAddr]) {
        wait_for(
            "the CA restore record to owe only the expected pairs",
            || (owed(fixture) == devices).then_some(()),
        );
    }

    /// The daemon restarted with CA off on a second pair and only that pair's restore on disk, its file at `mode`.
    fn other_pair_owed(mode: u32) -> (Fixture, Device) {
        let mut fixture = refusing_fixture();
        fixture.rig.link_down(&fixture.device);
        assert!(fixture.rig.stop(HANG_LIMIT).success());
        let other = fixture.rig.add_pods(Profile::default());
        other.pods.set_setting(CONVERSATION_AWARENESS, CA_OFF);
        write_owed(&fixture, &[other.address]);
        fs::set_permissions(restore_file(&fixture), fs::Permissions::from_mode(mode)).unwrap();
        fixture.rig.start();
        (fixture, other)
    }

    fn link_first_pair(fixture: &Fixture) {
        fixture.rig.link_up(&fixture.device);
        fixture.rig.wait_filled();
        // The fake's opening burst stops short of the CA setting, so it is reported here.
        fixture
            .device
            .pods
            .set_setting(CONVERSATION_AWARENESS, CA_ON);
        fixture
            .rig
            .wait_status("CA on", |state| state["conversational_awareness"] == true);
        fixture.rig.wait_sink_told();
        wait_node(&fixture.server);
        support::dictation::status(&fixture.rig, "armed");
        wait_mic(&fixture.rig, "ready");
    }

    /// Links `device` and waits for its CA to come back on and its record to go.
    fn assert_restored(fixture: &Fixture, device: &Device) {
        fixture.rig.link_up(device);
        device.pods.wait_heard(&ca(CA_ON), 1, HANG_LIMIT).unwrap();
        wait_cleared(fixture);
        let state = fixture.rig.wait_filled();
        assert_eq!(state["conversational_awareness"], true);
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
        let mut fixture = Fixture::new();
        fixture.rig.wait_logged(support::sleep::WATCHING);
        let logind = fixture.rig.logind();
        let _grant = logind.hold_inhibit();
        let before = Instant::now();
        let recorder = fixture.capture();
        let listed = fixture.list(CAPTURE);
        let pods = &fixture.device.pods;

        // Inhibit follows the Mode write, so recorder removal need not wait for the fake to read Mode.
        wait_for("Inhibit after Mode", || {
            (logind.method_calls() == [support::logind::INHIBIT]).then_some(())
        });
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());

        heard(&fixture, &doap_mode_on(), 1);
        let held = heard(&fixture, &doap_mode_off(), 1).duration_since(before);
        assert!(
            held >= MODE_SETTLE,
            "ModeOff followed the recorder start by {held:?}"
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

        let leaving = Instant::now();
        fixture.audio.remove_recorder(listed);
        let samples = recorder.finish();
        assert_sounds(&samples, " after the same-attempt DoAP retry");
        fixture.stopped(1);
        let off = heard(&fixture, &doap_mode_off(), 1);
        let restored = heard(&fixture, &ca(CA_ON), 1);
        assert!(restored >= off);
        let settled = restored.duration_since(leaving);
        assert!(
            settled >= MODE_SETTLE,
            "CA on followed recorder removal by {settled:?}"
        );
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
        fixture.rig.wait_logged(support::sleep::WATCHING);
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        fixture.streaming(2);
        assert_owed(&fixture);

        support::sleep::sleep(&mut fixture.rig);
        support::sleep::inhibitor_closed(&fixture.rig, 0);
        // The restore clears the record only after its on write, and the lock waits for that clear.
        assert!(
            !restore_file(&fixture).exists(),
            "the lock closed with CA owed"
        );
        let off = heard(&fixture, &doap_mode_off(), 1);
        let restored = heard(&fixture, &ca(CA_ON), 1);
        assert!(restored >= off);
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
            // Only an off is answered after its clear; an on is written without waiting for the disk.
            if enabled {
                wait_cleared(&fixture);
            }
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
        // A record the daemon never loaded, as a suspension leaves it when only its sync failed.
        write_owed(&fixture, &[fixture.device.address]);

        let args = ["set", "conversational_awareness", "false"];
        let original = deny(&fixture, WRITE_AND_SEARCH);
        let refused = [(); 2].map(|()| fixture.rig.client(&args));
        fs::set_permissions(state_directory(&fixture), original).unwrap();
        assert_owed(&fixture);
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
        fixture.finish();
    }

    #[test]
    fn an_explicit_write_over_a_denied_directory_never_strands_ca_off() {
        for (mode, word) in [
            (WRITE_AND_SEARCH, "true"),
            (WRITE_AND_SEARCH, "false"),
            (READ_AND_SEARCH, "true"),
            (READ_AND_SEARCH, "false"),
        ] {
            let mut fixture = refusing_fixture();
            let listed = fixture.list(CAPTURE);
            let recorder =
                support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
            fixture.streaming(2);
            assert_owed(&fixture);

            let original = deny(&fixture, mode);
            let result = fixture
                .rig
                .client(&["set", "conversational_awareness", word]);
            kill_process(fixture.rig.daemon().pid(), Signal::KILL).unwrap();
            assert!(!fixture.rig.exited(HANG_LIMIT).success());
            fs::set_permissions(state_directory(&fixture), original).unwrap();
            assert!(
                restore_file(&fixture).exists(),
                "the record was lost at {mode:o} after set {word}: {result:?}"
            );
            assert_owed(&fixture);
            // On already matches the record, so only off depends on clearing it first.
            assert_eq!(result.status.success(), word == "true", "{result:?}");
            let written = usize::from(word == "true");
            let restores = fixture.device.pods.heard();
            let restores = restores.iter().filter(|heard| heard.sdu == ca(CA_ON));
            assert_eq!(restores.count(), written, "at {mode:o} after set {word}");

            drop(recorder.finish());
            fixture.audio.remove_recorder(listed);
            fixture.rig.link_down(&fixture.device);
            fixture.rig.start();
            fixture.rig.link_up(&fixture.device);
            heard(&fixture, &ca(CA_ON), 1);
            wait_cleared(&fixture);
            let state = fixture.rig.wait_filled();
            assert_eq!(state["conversational_awareness"], true);
            fixture.no_uplink();
            fixture.finish();
        }
    }

    #[test]
    fn a_refused_replacement_keeps_both_pairs_owed() {
        let (mut fixture, other) = other_pair_owed(OWNER_FILE);
        link_first_pair(&fixture);
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        fixture.streaming(2);
        let both = [other.address, fixture.device.address];
        assert_eq!(owed(&fixture), both);

        let original = deny(&fixture, WRITE_AND_SEARCH);
        let refused = fixture
            .rig
            .client(&["set", "conversational_awareness", "false"]);
        kill_process(fixture.rig.daemon().pid(), Signal::KILL).unwrap();
        assert!(!fixture.rig.exited(HANG_LIMIT).success());
        fs::set_permissions(state_directory(&fixture), original).unwrap();
        assert!(!refused.status.success(), "{refused:?}");
        assert_eq!(owed(&fixture), both, "the refused write changed the record");

        drop(recorder.finish());
        fixture.audio.remove_recorder(listed);
        fixture.rig.link_down(&fixture.device);
        fixture.rig.start();
        fixture.rig.link_up(&fixture.device);
        heard(&fixture, &ca(CA_ON), 1);
        wait_owed(&fixture, &[other.address]);
        fixture.rig.link_down(&fixture.device);
        assert!(fixture.rig.stop(HANG_LIMIT).success());
        fixture.rig.start();
        assert_restored(&fixture, &other);
        fixture.finish();
    }

    #[test]
    fn a_record_unreadable_at_startup_survives_a_command_on_the_other_pair() {
        for readable_before_link in [true, false] {
            other_pair_survives(readable_before_link, true);
        }
    }

    #[test]
    fn a_record_unreadable_at_startup_survives_a_suspension_of_the_other_pair() {
        for readable_before_link in [true, false] {
            other_pair_survives(readable_before_link, false);
        }
    }

    fn other_pair_survives(readable_before_link: bool, command: bool) {
        let (mut fixture, other) = other_pair_owed(UNREADABLE);
        let log = fixture.rig.daemon().log();
        assert!(log.contains("ca restore: cannot read"), "{log}");
        let path = restore_file(&fixture);
        let readable = || fs::set_permissions(&path, fs::Permissions::from_mode(OWNER_FILE));
        if readable_before_link {
            readable().unwrap();
        }
        link_first_pair(&fixture);
        readable().unwrap();
        if command {
            let result = fixture
                .rig
                .client(&["set", "conversational_awareness", "true"]);
            assert!(result.status.success(), "{result:?}");
            assert_eq!(owed(&fixture), [other.address]);
        }
        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        fixture.streaming(2);
        assert_eq!(owed(&fixture), [other.address, fixture.device.address]);
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());
        fixture.stopped(1);
        heard(&fixture, &ca(CA_ON), usize::from(command).saturating_add(1));
        wait_owed(&fixture, &[other.address]);
        fixture.no_uplink();

        fixture.rig.link_down(&fixture.device);
        assert!(fixture.rig.stop(HANG_LIMIT).success());
        assert_eq!(owed(&fixture), [other.address]);
        fixture.rig.start();
        assert_restored(&fixture, &other);
        fixture.finish();
    }

    #[test]
    fn a_record_that_stays_unreadable_is_never_overwritten() {
        let (mut fixture, other) = other_pair_owed(UNREADABLE);
        link_first_pair(&fixture);
        let refused = fixture
            .rig
            .client(&["set", "conversational_awareness", "false"]);
        let error = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{refused:?}");
        assert!(error.contains("CA restore"), "{error}");

        let listed = fixture.list(CAPTURE);
        let recorder = support::pipewire::record(&fixture.rig, &fixture.server, "dictation.wav");
        uplink(&fixture);
        let path = restore_file(&fixture);
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), UNREADABLE, "the suspension replaced the record");
        let pods = &fixture.device.pods;
        assert!(pods.wait_heard(&ca(CA_OFF), 1, MODE_SETTLE).is_err());
        assert_eq!(pods.doap().starts(), 2);
        fixture.audio.remove_recorder(listed);
        drop(recorder.finish());

        let accepted = fixture
            .rig
            .client(&["set", "conversational_awareness", "true"]);
        assert!(accepted.status.success(), "{accepted:?}");
        assert_eq!(mode(), UNREADABLE, "the explicit on replaced the record");
        fs::set_permissions(&path, fs::Permissions::from_mode(OWNER_FILE)).unwrap();
        assert_eq!(owed(&fixture), [other.address]);
        fixture.rig.link_down(&fixture.device);
        assert!(fixture.rig.stop(HANG_LIMIT).success());
        fixture.rig.start();
        assert_restored(&fixture, &other);
        fixture.finish();
    }
}
