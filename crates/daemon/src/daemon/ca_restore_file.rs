//! The CA restore record is synced before changing the switch on the pods.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use pods_core::ca_restore::{self, CaRestore};

use super::{log, owner_file};

pub(super) const FILE_NAME: &str = "ca_restore.json";

/// What startup learned of the record; only a read that worked may stand for the file.
#[derive(Debug)]
pub(super) enum LoadOutcome {
    Loaded(CaRestore),
    Unreadable,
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

    use super::{CaRestore, FILE_NAME, LoadOutcome, load, read, save};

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
}
