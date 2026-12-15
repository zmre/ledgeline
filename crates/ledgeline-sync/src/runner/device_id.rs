//! This device's sync id: 12 random hex digits in `sync-device-id`, in the
//! **local data dir** every Ledgeline app on the device shares
//! (`dirs::data_local_dir()/ledgeline`, `$LEDGELINE_DATA_DIR`, or the Windows
//! portable zip's `data\` folder; the host passes it in).
//!
//! Never in `ledgeline.toml` (it travels with the books, so every device would
//! share one id), never in the global `ui-prefs.toml` (dotfile managers and
//! roaming profiles copy it between machines) and never in the cache (wiped
//! caches would leave stale device files behind).
//!
//! The id names the device's `.ledgeline-sync-<id>.toml` in the books. It is
//! random, never a host or user name.
//!
//! On macOS it sits in `~/Library/Application Support/ledgeline`, and copying
//! that folder to another Mac (Migration Assistant, a restored backup) copies
//! the id: delete `sync-device-id` on the copy so it makes its own.

use std::io;
use std::path::{Path, PathBuf};

use ledgeline_core::feeds::devices::DeviceId;

/// The file's name in the local data dir.
pub const FILE_NAME: &str = "sync-device-id";

/// The id file's path in `data_dir`.
#[must_use]
pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// The id kept in `data_dir`, made (and kept) on first use.
///
/// Two apps starting at once agree: the new id is written to a temp file and
/// hard-linked into place, which fails when another app got there first, and
/// then that app's id is read back. A file that doesn't hold an id (damaged,
/// hand-edited) is replaced with a fresh one.
///
/// # Errors
/// The folder can't be made or written, or the OS has no randomness.
pub fn load_or_create(data_dir: &Path) -> io::Result<DeviceId> {
    let path = path_in(data_dir);
    let damaged = match read(&path)? {
        Read::Id(id) => return Ok(id),
        Read::Missing => false,
        Read::Damaged => true,
    };
    std::fs::create_dir_all(data_dir)?;
    let mut bytes = [0u8; 6];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let id = DeviceId::from_bytes(bytes);
    // Named after the new id, so two apps (or threads) never share a temp.
    let temp = data_dir.join(format!(".{FILE_NAME}.{id}.tmp"));
    std::fs::write(&temp, format!("{id}\n"))?;
    if !damaged {
        match std::fs::hard_link(&temp, &path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&temp);
                return Ok(id);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                // Another app got there first: its id is the device's.
                let _ = std::fs::remove_file(&temp);
                if let Read::Id(theirs) = read(&path)? {
                    return Ok(theirs);
                }
            }
            // A filesystem without hard links (FAT on a USB stick): the
            // rename below.
            Err(_) => {}
        }
    }
    // Replace a damaged file (or place ours without a hard link), then
    // answer whatever is there now, so racing apps converge on one id.
    ledgeline_core::pinned::rename_replacing(&temp, &path)?;
    match read(&path)? {
        Read::Id(placed) => Ok(placed),
        _ => Ok(id),
    }
}

/// What the id file holds.
enum Read {
    Id(DeviceId),
    Missing,
    /// There, but not an id (or not text).
    Damaged,
}

fn read(path: &Path) -> io::Result<Read> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(DeviceId::parse(text.trim()).map_or(Read::Damaged, Read::Id)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Read::Missing),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => Ok(Read::Damaged),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_made_once_and_then_kept() {
        let dir = tempfile::tempdir().expect("dir");
        let data = dir.path().join("nested").join("ledgeline");
        let first = load_or_create(&data).expect("made");
        assert_eq!(first.as_str().len(), DeviceId::LEN);
        assert_eq!(load_or_create(&data).expect("read"), first);
        let text = std::fs::read_to_string(path_in(&data)).expect("file");
        assert_eq!(text, format!("{first}\n"));
        let leftovers = std::fs::read_dir(&data)
            .expect("list")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_damaged_file_is_replaced() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(path_in(dir.path()), "not an id").expect("write");
        let id = load_or_create(dir.path()).expect("made");
        assert_eq!(load_or_create(dir.path()).expect("read"), id);
        std::fs::write(path_in(dir.path()), [0xff, 0xfe]).expect("write");
        assert_ne!(load_or_create(dir.path()).expect("made"), id);
    }

    #[test]
    fn a_hand_written_id_is_used() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(path_in(dir.path()), "  0123456789ab\n").expect("write");
        assert_eq!(
            load_or_create(dir.path()).expect("read").as_str(),
            "0123456789ab"
        );
    }

    #[test]
    fn two_apps_racing_agree_on_one_id() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path().to_path_buf();
        let ids: Vec<DeviceId> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| load_or_create(&root).expect("id")))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("join"))
                .collect()
        });
        assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
    }
}
