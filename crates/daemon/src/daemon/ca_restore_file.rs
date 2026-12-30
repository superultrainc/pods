//! The CA restore record, read and synced by blocking jobs that the link driver owns and runs one at a time.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use pods_core::ca_restore::{self, CaRestore};
use pods_proto::addr::BdAddr;
#[cfg(test)]
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, spawn_blocking};

use super::{log, owner_file};

const UNFINISHED: &str = "ca restore: the write did not finish";

pub(super) const FILE_NAME: &str = "ca_restore.json";

/// What startup learned of the record; only a read that worked may stand for the file.
#[derive(Debug)]
pub(super) enum LoadOutcome {
    Loaded(CaRestore),
    Unreadable,
}

/// Changes to the record by device, each at most once, so two pairs never overwrite each other's debt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Edits {
    owe: CaRestore,
    clear: CaRestore,
}

impl Edits {
    pub(super) fn owe(&mut self, device: BdAddr) {
        self.clear.remove(device);
        self.owe.insert(device);
    }

    pub(super) fn clear(&mut self, device: BdAddr) {
        self.owe.remove(device);
        self.clear.insert(device);
    }

    pub(super) fn forget(&mut self, device: BdAddr) {
        self.owe.remove(device);
        self.clear.remove(device);
    }

    pub(super) fn clears(&self, device: BdAddr) -> bool {
        self.clear.contains(device)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.owe.is_empty() && self.clear.is_empty()
    }

    /// Drops what `saved` put on disk; a device wanted the other way since stays.
    pub(super) fn settle(&mut self, saved: &Self) {
        for device in saved.owe.devices() {
            self.owe.remove(device);
        }
        for device in saved.clear.devices() {
            self.clear.remove(device);
        }
    }

    pub(super) fn apply(&self, owed: &mut CaRestore) {
        for device in self.clear.devices() {
            owed.remove(device);
        }
        for device in self.owe.devices() {
            owed.insert(device);
        }
    }
}

/// One job's end: the record it started from, `None` when unreadable, and the record now synced.
#[derive(Debug)]
pub(super) struct Answer {
    pub(super) before: Option<CaRestore>,
    pub(super) saved: Result<CaRestore, String>,
}

/// Runs one job at a time on a blocking thread, so an idle daemon keeps none for the record.
#[derive(Debug)]
pub(super) struct Writer {
    /// Away with the job in flight, so a second job cannot start beside it.
    record: Option<Record>,
    job: Option<JoinHandle<(Record, Answer)>>,
    #[cfg(test)]
    held: Option<Held>,
}

/// The test's ends of a writer whose disk is the test.
#[cfg(test)]
#[derive(Debug)]
struct Held {
    jobs: mpsc::Sender<Edits>,
    answers: mpsc::Receiver<Answer>,
}

impl Writer {
    pub(super) fn start(path: PathBuf, loaded: LoadOutcome) -> Self {
        let known = match loaded {
            LoadOutcome::Loaded(owed) => Some(owed),
            LoadOutcome::Unreadable => None,
        };
        Self {
            record: Some(Record {
                path,
                known,
                unsynced: false,
            }),
            job: None,
            #[cfg(test)]
            held: None,
        }
    }

    /// The driver submits only once the last job is answered.
    pub(super) fn submit(&mut self, edits: Edits) {
        #[cfg(test)]
        if let Some(held) = &self.held {
            held.jobs.try_send(edits).unwrap();
            return;
        }
        // A record lost to a panicked job starts none, and `poll_answer` then says so.
        if let Some(mut record) = self.record.take() {
            self.job = Some(spawn_blocking(move || {
                let answer = record.edit(&edits);
                (record, answer)
            }));
        }
    }

    pub(super) fn poll_answer(&mut self, context: &mut Context<'_>) -> Poll<Answer> {
        #[cfg(test)]
        if let Some(held) = &mut self.held {
            return held.answers.poll_recv(context).map(Option::unwrap);
        }
        let ended = match &mut self.job {
            Some(job) => ready!(Pin::new(job).poll(context)).map_err(|error| error.to_string()),
            None => Err("an earlier job panicked".to_owned()),
        };
        self.job = None;
        Poll::Ready(match ended {
            Ok((record, answer)) => {
                self.record = Some(record);
                answer
            }
            Err(error) => Answer {
                before: None,
                saved: Err(format!("{UNFINISHED}: {error}")),
            },
        })
    }

    /// Returns once the job in flight is on disk or refused.
    pub(super) async fn finish(self) {
        if let Some(job) = self.job
            && let Err(error) = job.await
        {
            log(&format!("{UNFINISHED}: {error}"));
        }
    }

    /// A writer whose disk is the test, which takes each job and answers it when it likes.
    #[cfg(test)]
    pub(super) fn held() -> (Self, mpsc::Receiver<Edits>, mpsc::Sender<Answer>) {
        let (jobs, asked) = mpsc::channel(1);
        let (told, answers) = mpsc::channel(1);
        let writer = Self {
            record: None,
            job: None,
            held: Some(Held { jobs, answers }),
        };
        (writer, asked, told)
    }
}

/// What the jobs know of the file.
#[derive(Debug)]
struct Record {
    path: PathBuf,
    /// What the disk was last known to hold; `None` until a read works, and after any failure.
    known: Option<CaRestore>,
    /// A failed save changed the file, so the next one syncs even with nothing else to change.
    unsynced: bool,
}

impl Record {
    fn edit(&mut self, edits: &Edits) -> Answer {
        // A debt only the disk has must be seen by a load and by a clear, while an addition can trust the last read.
        let trusted = self
            .known
            .take()
            .filter(|_| !edits.owe.is_empty() && edits.clear.is_empty());
        let before = match trusted.map_or_else(|| read(&self.path), Ok) {
            Ok(before) => before,
            Err(error) => {
                return Answer {
                    before: None,
                    saved: Err(error),
                };
            }
        };
        let mut owed = before.clone();
        edits.apply(&mut owed);
        let saved = if owed == before && !self.unsynced {
            Ok(())
        } else {
            save(&self.path, &owed)
        };
        match saved {
            Ok(()) => {
                self.unsynced = false;
                self.known = Some(owed.clone());
            }
            // A refusal that left the file as it was leaves nothing to sync either.
            Err(_) => self.unsynced |= read(&self.path).map_or(true, |now| now != before),
        }
        Answer {
            before: Some(before),
            saved: saved.map(|()| owed),
        }
    }
}

pub(super) fn load(path: &Path) -> LoadOutcome {
    match read(path) {
        Ok(owed) => LoadOutcome::Loaded(owed),
        Err(error) => {
            log(&error);
            LoadOutcome::Unreadable
        }
    }
}

/// A missing or malformed record owes nothing; a record that cannot be read is an error.
pub(super) fn read(path: &Path) -> Result<CaRestore, String> {
    let bytes = owner_file::read_private(path)
        .map_err(|error| format!("ca restore: cannot read {}: {error}", path.display()))?;
    let Some(bytes) = bytes else {
        return Ok(CaRestore::default());
    };
    Ok(ca_restore::parse(&String::from_utf8_lossy(&bytes))
        .inspect_err(|error| {
            log(&format!(
                "ca restore: {} unreadable: {error}",
                path.display()
            ));
        })
        .unwrap_or_default())
}

pub(super) fn save(path: &Path, owed: &CaRestore) -> Result<(), String> {
    if !owed.is_empty() {
        return owner_file::write_sync_ready(path, ca_restore::render(owed).as_bytes())
            .map_err(|error| format!("ca restore: cannot write {}: {error}", path.display()));
    }
    let parent = path
        .parent()
        .ok_or_else(|| format!("ca restore: {} has no directory", path.display()))?;
    let sync_error = |error| format!("ca restore: cannot sync {}: {error}", parent.display());
    // Opened first, so a directory that cannot be synced keeps its record.
    let directory = owner_file::open_directory(parent).map_err(sync_error)?;
    if let Err(error) = fs::remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(format!(
            "ca restore: cannot remove {}: {error}",
            path.display()
        ));
    }
    owner_file::sync_opened(&directory, parent).map_err(sync_error)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use pods_proto::addr::BdAddr;

    use tokio::runtime::Builder;

    use super::{CaRestore, Edits, FILE_NAME, LoadOutcome, Record, Writer, load, read, save};

    #[test]
    fn a_missing_or_truncated_record_leaves_startup_with_no_debt() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        assert!(read(&path).unwrap().is_empty());
        fs::write(&path, br#"{"version":1,"devices":["#).unwrap();
        assert!(read(&path).unwrap().is_empty());
    }

    #[test]
    fn removal_and_replacement_persist_only_the_devices_still_owed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        let mut owed = CaRestore::default();
        let [first, second] = [1, 2].map(|last| BdAddr::from([2, 0, 0, 0, 0, last]));
        owed.insert(first);
        owed.insert(second);
        save(&path, &owed).unwrap();
        assert_eq!(read(&path).unwrap(), owed);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        owed.remove(first);
        save(&path, &owed).unwrap();
        assert_eq!(read(&path).unwrap(), owed);
        owed.remove(second);
        save(&path, &owed).unwrap();
        assert!(!path.exists());
        assert!(fs::read_dir(directory.path()).unwrap().next().is_none());
    }
    #[test]
    fn only_a_failed_read_leaves_the_record_unreadable() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        assert!(matches!(load(&path), LoadOutcome::Loaded(owed) if owed.is_empty()));
        fs::write(&path, b"not a record").unwrap();
        assert!(matches!(load(&path), LoadOutcome::Loaded(owed) if owed.is_empty()));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(matches!(load(&path), LoadOutcome::Unreadable));
    }

    #[test]
    fn a_directory_that_cannot_be_synced_keeps_the_record_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        let [first, second] = [1, 2].map(|last| BdAddr::from([2, 0, 0, 0, 0, last]));
        let mut both = CaRestore::default();
        both.insert(first);
        both.insert(second);
        save(&path, &both).unwrap();
        let mut one = both.clone();
        one.remove(first);
        for owed in [CaRestore::default(), one] {
            // Write and search permit the change, while opening the directory to sync it requires read.
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o300)).unwrap();
            let refused = save(&path, &owed);
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
            assert!(refused.unwrap_err().contains("syncing"));
            assert_eq!(read(&path).unwrap(), both);
            assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_job_is_saved_even_when_the_driver_is_gone_before_it_ends() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        let device = BdAddr::from([2, 0, 0, 0, 0, 1]);
        let runtime = Builder::new_current_thread().build().unwrap();
        runtime.block_on(async {
            let mut writer = Writer::start(path.clone(), LoadOutcome::Loaded(CaRestore::default()));
            let mut edits = Edits::default();
            edits.owe(device);
            writer.submit(edits);
        });
        // As at the daemon's end: the runtime waits for the job it started.
        drop(runtime);
        assert!(read(&path).unwrap().contains(device));
    }

    #[test]
    fn a_clear_finds_a_debt_only_the_disk_has_and_leaves_the_other_pairs() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        let [first, second] = [1, 2].map(|last| BdAddr::from([2, 0, 0, 0, 0, last]));
        let mut disk = CaRestore::default();
        disk.insert(first);
        disk.insert(second);
        save(&path, &disk).unwrap();
        let mut record = Record {
            path: path.clone(),
            known: Some(CaRestore::default()),
            unsynced: false,
        };
        let mut edits = Edits::default();
        edits.clear(first);
        let answer = record.edit(&edits);
        assert_eq!(answer.before, Some(disk.clone()));
        disk.remove(first);
        assert_eq!(answer.saved, Ok(disk.clone()));
        assert_eq!(read(&path).unwrap(), disk);
    }
}
