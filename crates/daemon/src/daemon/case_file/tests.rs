//! Support tests: the case file read at start and written on each new reading, inside a temporary directory.

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use pods_core::case_memory::{self, CaseMemory};
use pods_proto::addr::BdAddr;
use pods_proto::battery::Charge;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until};

use super::{FILE_NAME, follow, load, save};
use crate::daemon::paused::on_paused_clock;

/// `RETRY_PAUSE`, written out so a drifted pause goes red.
const RETRY_PAUSE: Duration = Duration::from_millis(2000);

/// Inside the pause, when the directory standing at the file's path is taken away.
const REPAIRED_AFTER: Duration = Duration::from_millis(500);

/// The paused clock's step, so the write is seen on neither side of the pause.
const TICK: Duration = Duration::from_millis(1);

fn memory(level: u8) -> CaseMemory {
    CaseMemory {
        device: BdAddr::from([0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f]),
        charge: Charge {
            level,
            charging: false,
        },
        seen: 1_795_000_000,
    }
}

#[test]
fn an_absent_or_damaged_file_restores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    assert_eq!(load(&path), None, "absent");
    fs::write(&path, "{\"version\":1}\n").unwrap();
    assert_eq!(load(&path), None, "damaged");
}

/// A byte no UTF-8 text holds, which the loader reads as U+FFFD.
const INVALID_UTF8: u8 = 0xff;

/// The bytes of `memory(83)` with `inside` replaced by `damaged`, its `~` standing for an invalid byte.
fn damaged_83(inside: &str, damaged: &str) -> Vec<u8> {
    case_memory::render(&memory(83))
        .replacen(inside, damaged, 1)
        .into_bytes()
        .into_iter()
        .map(|byte| if byte == b'~' { INVALID_UTF8 } else { byte })
        .collect()
}

#[test]
fn an_invalid_byte_inside_the_device_or_the_percent_restores_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    fs::write(&path, case_memory::render(&memory(83))).unwrap();
    assert_eq!(load(&path), Some(memory(83)), "intact");
    let rows = [
        ("device", damaged_83("0a1b2c3d4e5f", "0a1b2c~d4e5f")),
        ("percent", damaged_83(":83,", ":8~,")),
    ];
    for (row, bytes) in rows {
        assert!(bytes.contains(&INVALID_UTF8), "{row}: nothing was damaged");
        fs::write(&path, bytes).unwrap();
        assert_eq!(load(&path), None, "{row}");
    }
}

#[test]
fn each_new_reading_is_written_and_read_back_at_the_next_start() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let (kept, changes) = watch::channel(None);
        let follower = tokio::spawn(follow(changes, path.clone(), None));
        kept.send_replace(Some(memory(83)));
        holds(&path, memory(83)).await;
        kept.send_replace(Some(memory(84)));
        drop(kept);
        follower.await.unwrap();
        assert_eq!(load(&path), Some(memory(84)));
    });
}

#[test]
fn a_reading_sent_before_the_writer_starts_is_written() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let loaded = Some(memory(83));
        let (kept, changes) = watch::channel(loaded);
        kept.send_replace(Some(memory(84)));
        let follower = tokio::spawn(follow(changes, path.clone(), loaded));
        drop(kept);
        follower.await.unwrap();
        assert_eq!(load(&path), Some(memory(84)));
    });
}

#[test]
fn the_memory_already_written_is_not_written_again() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let loaded = Some(memory(83));
        let (kept, changes) = watch::channel(loaded);
        let follower = tokio::spawn(follow(changes, path.clone(), loaded));
        kept.send_replace(loaded);
        drop(kept);
        follower.await.unwrap();
        assert!(!path.exists(), "the loaded memory was written again");
    });
}

#[test]
fn a_failed_write_is_tried_again_the_retry_pause_after() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        // A directory at the file's path fails every write until it is gone.
        fs::create_dir(&path).unwrap();
        let (kept, changes) = watch::channel(None);
        let follower = tokio::spawn(follow(changes, path.clone(), None));
        let tried = Instant::now();
        kept.send_replace(Some(memory(83)));
        sleep(REPAIRED_AFTER).await;
        fs::remove_dir(&path).unwrap();
        sleep_until(tried + RETRY_PAUSE - TICK).await;
        assert!(!path.exists(), "written before the pause ended");
        sleep_until(tried + RETRY_PAUSE + TICK).await;
        assert_eq!(
            load(&path),
            Some(memory(83)),
            "not written once the pause ended"
        );
        drop(kept);
        follower.await.unwrap();
    });
}

#[test]
fn a_forgotten_memory_removes_the_file() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let loaded = Some(memory(83));
        fs::write(&path, case_memory::render(&memory(83))).unwrap();
        let (kept, changes) = watch::channel(loaded);
        let follower = tokio::spawn(follow(changes, path.clone(), loaded));
        kept.send_replace(None);
        drop(kept);
        follower.await.unwrap();
        assert!(!path.exists(), "the forgotten memory is still on disk");
    });
}

/// Write and search without read: a removal inside succeeds, and opening the directory to sync it fails.
const NO_READ: u32 = 0o300;

/// The mode the temporary directory is handed back with.
const OWNER_ALL: u32 = 0o700;

#[test]
fn a_removal_fails_until_its_directory_is_synced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    fs::write(&path, case_memory::render(&memory(83))).unwrap();
    fs::set_permissions(dir.path(), Permissions::from_mode(NO_READ)).unwrap();
    let removed = save(&path, None);
    let absent_after_first_save = path.try_exists();
    let retried = save(&path, None);
    fs::set_permissions(dir.path(), Permissions::from_mode(OWNER_ALL)).unwrap();
    let recovered = save(&path, None);
    assert!(
        matches!(absent_after_first_save, Ok(false)),
        "the first save did not unlink: {absent_after_first_save:?}"
    );
    assert!(!path.exists(), "the file was not removed");
    assert!(
        matches!(&removed, Err(error) if error.contains("syncing")),
        "the unsynced removal counted as done: {removed:?}"
    );
    assert!(
        matches!(&retried, Err(error) if error.contains("syncing")),
        "the retry found the file gone and skipped the sync: {retried:?}"
    );
    assert_eq!(recovered, Ok(()), "the synced retry still failed");
}

#[test]
fn a_removal_inside_a_missing_directory_counts_as_done() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gone").join(FILE_NAME);
    assert_eq!(save(&path, None), Ok(()));
}

/// A directory at `path` in place of the file, which fails each write and removal until it is gone.
fn block(path: &Path) {
    if path.exists() {
        fs::remove_file(path).unwrap();
    }
    fs::create_dir(path).unwrap();
}

/// The directory gone and `held` on disk, as a rename that landed before the step that failed leaves it.
fn unblock_holding(path: &Path, held: CaseMemory) {
    fs::remove_dir(path).unwrap();
    fs::write(path, case_memory::render(&held)).unwrap();
}

#[test]
fn after_a_failed_write_the_latest_memory_is_written_whatever_it_is() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let loaded = Some(memory(83));
        fs::write(&path, case_memory::render(&memory(83))).unwrap();
        let (kept, changes) = watch::channel(loaded);
        let follower = tokio::spawn(follow(changes, path.clone(), loaded));
        block(&path);
        kept.send_replace(Some(memory(84)));
        sleep(REPAIRED_AFTER).await;
        unblock_holding(&path, memory(84));
        kept.send_replace(loaded);
        drop(kept);
        follower.await.unwrap();
        assert_eq!(
            load(&path),
            Some(memory(83)),
            "the file kept the failed write"
        );
    });
}

#[test]
fn after_a_failed_removal_the_file_is_removed_the_retry_pause_after() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let loaded = Some(memory(83));
        let (kept, changes) = watch::channel(loaded);
        let follower = tokio::spawn(follow(changes, path.clone(), loaded));
        block(&path);
        let tried = Instant::now();
        kept.send_replace(None);
        sleep(REPAIRED_AFTER).await;
        unblock_holding(&path, memory(83));
        sleep_until(tried + RETRY_PAUSE - TICK).await;
        assert!(path.exists(), "removed before the pause ended");
        sleep_until(tried + RETRY_PAUSE + TICK).await;
        assert!(!path.exists(), "the removal was not tried again");
        drop(kept);
        follower.await.unwrap();
    });
}

/// Waits on the paused clock until the file at `path` reads back `wanted`.
async fn holds(path: &Path, wanted: CaseMemory) {
    while load(path) != Some(wanted) {
        sleep(TICK).await;
    }
}
