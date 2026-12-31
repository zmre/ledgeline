//! Which folder a report file on this computer belongs to.

use std::path::{Path, PathBuf};

/// The report root for a report in `start` (canonical): the nearest folder
/// at or above it holding `ledgeline.toml`, `.mbr/` or `.git`, below the
/// home folder; else `start` itself.
///
/// Outside the home folder the climb is bounded too (security finding 13):
/// it never crosses onto another file system (a mount, a volume), never
/// takes the file system's root (`/`, `C:\`) itself, and never enters a
/// folder anyone may write to (`/tmp`), so a marker someone else left there
/// (`/tmp/.git`, `/ledgeline.toml`) can't make a far larger folder the
/// root. Under the home folder it is as it always was.
#[must_use]
pub fn find_root(start: &Path) -> PathBuf {
    let home = std::env::home_dir();
    find_root_below(start, home.as_deref())
}

/// [`find_root`] with the home folder given.
fn find_root_below(start: &Path, home: Option<&Path>) -> PathBuf {
    let under_home = home.is_some_and(|home| start.starts_with(home) && start != home);
    let device = device_of(start);
    start
        .ancestors()
        .take_while(|dir| home != Some(*dir))
        .take_while(|dir| {
            under_home
                || (dir.parent().is_some() && device_of(dir) == device && !anyone_writes(dir))
        })
        .find(|dir| {
            dir.join("ledgeline.toml").is_file()
                || dir.join(".mbr").is_dir()
                || dir.join(".git").exists()
        })
        .unwrap_or(start)
        .to_path_buf()
}

/// The file system `dir` is on (Unix), or `None` (elsewhere, or unreadable;
/// then only the root bound applies).
#[cfg(unix)]
fn device_of(dir: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(dir).ok().map(|meta| meta.dev())
}

#[cfg(not(unix))]
fn device_of(_dir: &Path) -> Option<u64> {
    None
}

/// Whether anyone may create files in `dir` (Unix's other-write bit).
#[cfg(unix)]
fn anyone_writes(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(dir).is_ok_and(|meta| meta.permissions().mode() & 0o002 != 0)
}

#[cfg(not(unix))]
fn anyone_writes(_dir: &Path) -> bool {
    false
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn mkdir(dir: &Path) {
        std::fs::create_dir_all(dir).expect("mkdir");
    }

    // Security finding 13: outside the home folder the climb stops before a
    // folder anyone can write to and never takes `/`; under it, as before.
    #[test]
    fn the_root_climb_is_bounded_outside_home() {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical");
        let shared = base.join("shared");
        let reports = shared.join("project/reports");
        mkdir(&reports);
        mkdir(&shared.join(".git"));
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777)).expect("chmod");
        // Outside "home": the planted marker in the shared folder is ignored.
        let home = base.join("home");
        assert_eq!(find_root_below(&reports, Some(&home)), reports);
        // A marker of the project's own is still found.
        mkdir(&shared.join("project/.git"));
        assert_eq!(
            find_root_below(&reports, Some(&home)),
            shared.join("project")
        );
        // Under "home", the climb is as it was: the shared marker counts.
        std::fs::remove_dir(shared.join("project/.git")).expect("rm");
        assert_eq!(find_root_below(&reports, Some(&base)), shared);
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
}
