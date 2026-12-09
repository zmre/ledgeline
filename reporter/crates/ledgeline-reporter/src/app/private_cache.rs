//! Where Reporter keeps what it writes for itself (its MBR page templates,
//! the sample folders): the app's cache folder, else — on a system with no
//! cache folder — one folder under the temp directory that must be private
//! to this user (security finding 11).
//!
//! A shared temp directory (`/tmp` on Linux) lets anyone create a folder
//! name first. So the fallback is created mode `0700` and, whether it was
//! just made or already there, must be a real folder (not a link), have no
//! group or other permission bits, and be owned by this user — checked
//! against a file this process creates in it, so no user-id call is needed.
//! Anything else is refused with a reason, and the caller goes without
//! (MBR's own templates; no sample).

use std::path::{Path, PathBuf};

use ledgeline_shell::AppDirs;

/// The fallback's name under the temp directory.
const TEMP_FALLBACK: &str = "ledgeline-reporter-cache";

/// The folder Reporter's own files go under: the cache folder when there is
/// one, else the private temp fallback.
///
/// # Errors
/// The fallback couldn't be made, or isn't private to this user.
pub(crate) fn base(dirs: &AppDirs) -> Result<PathBuf, String> {
    match &dirs.cache_dir {
        Some(cache) => Ok(cache.clone()),
        None => {
            let dir = dirs.temp_dir.join(TEMP_FALLBACK);
            ensure_private(&dir)?;
            Ok(dir)
        }
    }
}

/// Make `dir` (its parent must exist) private to this user, or say why it
/// isn't.
#[cfg(unix)]
pub(crate) fn ensure_private(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};

    let shown = dir.display();
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("{shown}: {error}")),
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{shown}: {e}"))?;
    if !meta.file_type().is_dir() {
        return Err(format!("{shown} is not a folder (or is a link); not used"));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!(
            "{shown} can be read or written by other users; not used"
        ));
    }
    // A file this process creates is owned by this user: the folder must be
    // too. (Creating one also fails outright in a 0700 folder someone else
    // owns.)
    let probe = dir.join(format!(".owner-probe-{}", std::process::id()));
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&probe)
        .and_then(|file| file.metadata());
    let _ = std::fs::remove_file(&probe);
    let mine = made.map_err(|e| format!("{shown}: {e}"))?.uid();
    if meta.uid() != mine {
        return Err(format!("{shown} belongs to another user; not used"));
    }
    Ok(())
}

/// Elsewhere the temp directory is the user's own; the folder is made.
#[cfg(not(unix))]
pub(crate) fn ensure_private(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn no_cache(temp: &Path) -> AppDirs {
        AppDirs {
            cache_dir: None,
            temp_dir: temp.to_path_buf(),
            ..AppDirs::under(temp)
        }
    }

    #[test]
    fn the_cache_folder_is_used_as_it_is() {
        let root = tempfile::tempdir().expect("tempdir");
        let dirs = AppDirs::under(root.path());
        assert_eq!(
            base(&dirs),
            Ok(dirs.cache_dir.clone().expect("a cache dir"))
        );
    }

    // Security finding 11: the temp fallback is made private, and one that
    // isn't (made by someone else first) is refused.
    #[test]
    fn the_temp_fallback_is_private_or_refused() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dirs = no_cache(temp.path());
        let made = base(&dirs).expect("made");
        assert_eq!(made, temp.path().join(TEMP_FALLBACK));
        let mode = std::fs::metadata(&made).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert_eq!(base(&dirs), Ok(made.clone()), "again: still fine");
        assert_eq!(
            std::fs::read_dir(&made).expect("list").count(),
            0,
            "the probe is gone"
        );
        // Opened up (as a folder someone else made for us would be): refused.
        std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        let error = base(&dirs).expect_err("refused");
        assert!(error.contains("other users"), "{error}");
        // A link in its place: refused.
        std::fs::remove_dir(&made).expect("rm");
        let elsewhere = temp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("mkdir");
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700))
            .expect("chmod");
        std::os::unix::fs::symlink(&elsewhere, &made).expect("symlink");
        let error = base(&dirs).expect_err("refused");
        assert!(error.contains("is a link"), "{error}");
    }
}
