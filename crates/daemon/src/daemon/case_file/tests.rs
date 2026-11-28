//! Support tests: the case file read at start and written on each new reading, inside a temporary directory.

use std::fs;

use pods_core::case_memory::CaseMemory;
use pods_proto::addr::BdAddr;
use pods_proto::battery::Charge;
use tokio::sync::watch;

use super::{FILE_NAME, follow, load};
use crate::daemon::paused::on_paused_clock;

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

#[test]
fn each_new_reading_is_written_and_read_back_at_the_next_start() {
    on_paused_clock(async {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let (kept, changes) = watch::channel(None);
        let follower = tokio::spawn(follow(changes, path.clone(), None));
        kept.send_replace(Some(memory(83)));
        tokio::task::yield_now().await;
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
