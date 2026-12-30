//! The CA restore record is synced before changing the switch on the pods.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use pods_core::ca_restore::{self, CaRestore};

use super::{log, owner_file};

pub(super) const FILE_NAME: &str = "ca_restore.json";

pub(super) fn load(path: &Path) -> CaRestore {
    read(path)
        .inspect_err(|error| log(error))
        .unwrap_or_default()
}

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
        return owner_file::write(path, ca_restore::render(owed).as_bytes())
            .map_err(|error| format!("ca restore: cannot write {}: {error}", path.display()));
    }
    if let Err(error) = fs::remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(format!(
            "ca restore: cannot remove {}: {error}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        owner_file::sync_directory(parent)
            .map_err(|error| format!("ca restore: cannot sync {}: {error}", parent.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use pods_proto::addr::BdAddr;

    use super::{CaRestore, FILE_NAME, load, save};

    #[test]
    fn a_missing_or_truncated_record_leaves_startup_with_no_debt() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        assert!(load(&path).is_empty());
        fs::write(&path, br#"{"version":1,"devices":["#).unwrap();
        assert!(load(&path).is_empty());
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
        assert_eq!(load(&path), owed);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        owed.remove(first);
        save(&path, &owed).unwrap();
        assert_eq!(load(&path), owed);
        owed.remove(second);
        save(&path, &owed).unwrap();
        assert!(!path.exists());
        assert!(fs::read_dir(directory.path()).unwrap().next().is_none());
    }
}
