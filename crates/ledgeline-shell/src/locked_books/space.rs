//! How much more fits in protected books, whose size was chosen when they were
//! made.

use std::path::Path;

/// Below this, books are nearly full whatever their size.
const LOW: u64 = 10 * 1024 * 1024;
/// A save writes the whole file beside the old one before it replaces it.
const SAVES_OF_THE_LARGEST: u64 = 3;

/// The bytes that can still be saved in `folder`.
#[cfg(unix)]
pub(super) fn room(folder: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(folder).ok()?;
    Some(disk.f_bavail.saturating_mul(disk.f_frsize))
}

#[cfg(not(unix))]
pub(super) fn room(_folder: &Path) -> Option<u64> {
    None
}

/// Whether to say so when `left` bytes fit, in books whose largest journal has
/// `largest`.
pub(super) fn is_low(left: u64, largest: u64) -> bool {
    left < LOW || left < largest.saturating_mul(SAVES_OF_THE_LARGEST)
}

/// `bytes` as a person would say it: "8 MB", "640 KB".
pub(super) fn in_words(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * KB;
    if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else {
        format!("{} KB", bytes / KB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_goes_by_the_largest_journal_too() {
        const MB: u64 = 1024 * 1024;
        assert!(is_low(9 * MB, 0));
        assert!(!is_low(11 * MB, 3 * MB));
        assert!(is_low(11 * MB, 4 * MB));
        assert_eq!(in_words(8 * MB + 1), "8 MB");
        assert_eq!(in_words(640 * 1024), "640 KB");
    }

    #[cfg(unix)]
    #[test]
    fn a_real_folder_has_some_room() {
        assert!(room(&std::env::temp_dir()).is_some_and(|left| left > 0));
        assert_eq!(room(Path::new("/no/such/folder")), None);
    }
}
