//! The last case reading in `case.json` beside the state file, read once at start and written when the reading changes.

use std::path::{Path, PathBuf};

use pods_core::case_memory::{self, CaseMemory};
use tokio::sync::watch;
use tokio::task::spawn_blocking;

use super::{log, owner_file};

pub(super) const FILE_NAME: &str = "case.json";

/// The memory kept at the last stop, or none when the file is absent or unreadable.
pub(super) fn load(path: &Path) -> Option<CaseMemory> {
    let text = match owner_file::read_private(path) {
        Ok(Some(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        Ok(None) => return None,
        Err(error) => {
            log(&format!("case: cannot read {}: {error}", path.display()));
            return None;
        }
    };
    case_memory::parse(&text)
        .inspect_err(|error| log(&format!("case: {} unreadable: {error}", path.display())))
        .ok()
}

/// Seconds since the Unix epoch; a clock before it reads as 0, which no kept reading is fresh at.
#[expect(
    clippy::disallowed_types,
    reason = "a reading kept across restarts needs the wall clock; the core still takes it as an input"
)]
pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Writes each memory that differs from `written`, the one loaded at start; a lost write is logged and not retried.
pub(super) async fn follow(
    mut changes: watch::Receiver<Option<CaseMemory>>,
    path: PathBuf,
    mut written: Option<CaseMemory>,
) {
    loop {
        let open = changes.changed().await.is_ok();
        let latest = *changes.borrow_and_update();
        if let Some(memory) = latest.filter(|memory| Some(*memory) != written) {
            let target = path.clone();
            let text = case_memory::render(&memory);
            match spawn_blocking(move || owner_file::write(&target, text.as_bytes())).await {
                Ok(Ok(())) => written = Some(memory),
                Ok(Err(step)) => log(&format!("case: cannot write {}: {step}", path.display())),
                Err(error) => log(&format!("case: the write did not finish: {error}")),
            }
        }
        if !open {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
