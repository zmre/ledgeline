//! Opening another app on the same books: the invoicer's and Reporter's
//! "Open in Ledgeline", Ledgeline's "Open in Ledgeline Invoicer" (its
//! Invoices page) and "Open in Ledgeline Reporter". Reporter
//! takes a journal as it takes a folder: it opens the journal's folder. A
//! report after it ([`open_at`]) is the one it opens there.
//!
//! The journal is one argument to a fixed program, never a shell:
//!
//! - **macOS**: Launch Services by bundle id, `/usr/bin/open -b <id>
//!   <journal>`. Both apps take a document handed to them (tao's `Opened`),
//!   so the other app opens these books, or switches to them. `open` waits
//!   only for the hand-off, and fails when no app has the id: the app isn't
//!   installed.
//! - **Windows and Linux**: the other app's executable started on the
//!   journal (`<exe> <journal>` opens its window on those books), found by
//!   [`candidates`]: beside this one, in its per-user install folder, then on
//!   `PATH`. Not waited for: it runs as long as its window does.

use std::path::{Path, PathBuf};

/// The other app, as this one finds and starts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Companion {
    /// What the user calls it, in an error ("Ledgeline Invoicer isn't
    /// installed on this Mac").
    pub name: &'static str,
    /// Its macOS bundle id (`CFBundleIdentifier`).
    pub bundle_id: &'static str,
    /// Its executable's name, without Windows' `.exe`.
    pub exe: &'static str,
    /// Its per-user install folder under `%LOCALAPPDATA%\Programs` (its MSI,
    /// `assets/windows/*.wxs`).
    pub install_folder: &'static str,
}

/// Ledgeline (`assets/Info.plist.in`, `assets/windows/ledgeline.wxs`).
pub const LEDGELINE: Companion = Companion {
    name: "Ledgeline",
    bundle_id: "com.zmre.ledgeline",
    exe: "ledgeline",
    install_folder: "Ledgeline",
};

/// Ledgeline Invoicer (`assets/invoicer/Info.plist.in`,
/// `assets/windows/ledgeline-invoicer.wxs`).
pub const INVOICER: Companion = Companion {
    name: "Ledgeline Invoicer",
    bundle_id: "com.zmre.ledgeline.invoicer",
    exe: "ledgeline-invoicer",
    install_folder: "Ledgeline Invoicer",
};

/// Ledgeline Reporter (`assets/reporter/Info.plist.in`,
/// `assets/windows/ledgeline-reporter.wxs`).
pub const REPORTER: Companion = Companion {
    name: "Ledgeline Reporter",
    bundle_id: "com.zmre.ledgeline.reporter",
    exe: "ledgeline-reporter",
    install_folder: "Ledgeline Reporter",
};

impl Companion {
    /// The executable's file name on this platform.
    #[must_use]
    pub fn exe_file(&self) -> String {
        if cfg!(windows) {
            format!("{}.exe", self.exe)
        } else {
            self.exe.to_string()
        }
    }
}

/// Where to look for `app`'s executable, in order: beside this one (a
/// portable or development build), its per-user install
/// (`%LOCALAPPDATA%\Programs\<install folder>`; `local_app_data` is `None`
/// off Windows), then each folder of `path` (`$PATH`).
///
/// Pure, so it is compiled and unit-tested everywhere; macOS finds the app
/// by bundle id instead.
#[must_use]
pub fn candidates(
    app: &Companion,
    exe_dir: Option<&Path>,
    local_app_data: Option<&Path>,
    path: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let exe = app.exe_file();
    let installed = local_app_data.map(|d| d.join("Programs").join(app.install_folder));
    exe_dir
        .map(Path::to_path_buf)
        .into_iter()
        .chain(installed)
        .chain(path.into_iter().flat_map(std::env::split_paths))
        // A relative `$PATH` entry would depend on the working folder.
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&exe))
        .collect()
}

/// Open `app` on the books whose main journal is `journal` (an absolute
/// path the caller took from the open books, never from a request).
///
/// # Errors
/// A sentence for the user: the app isn't installed, or couldn't be started.
pub fn open(app: &Companion, journal: &Path) -> Result<(), String> {
    open_at(app, journal, None)
}

/// [`open`], and there at the file `document` (a report, for Reporter): the
/// books come first, since an older version of the other app takes the first
/// document alone. `journal` may be a folder where the other app takes one.
///
/// # Errors
/// As [`open`].
#[cfg(target_os = "macos")]
pub fn open_at(app: &Companion, journal: &Path, document: Option<&Path>) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/open")
        .args(["-b", app.bundle_id])
        .arg(journal)
        .args(document)
        .output()
        .map_err(|e| format!("couldn't open {}: {e}", app.name))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("{} isn't installed on this Mac", app.name))
    }
}

/// [`open`], and there at the file `document` (a report, for Reporter).
/// `journal` may be a folder where the other app takes one.
///
/// # Errors
/// As [`open`].
#[cfg(not(target_os = "macos"))]
pub fn open_at(app: &Companion, journal: &Path, document: Option<&Path>) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let local_app_data = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        None
    };
    let path = std::env::var_os("PATH");
    let binary = candidates(
        app,
        exe_dir.as_deref(),
        local_app_data.as_deref(),
        path.as_deref(),
    )
    .into_iter()
    .find(|candidate| candidate.is_file())
    .ok_or_else(|| format!("{} isn't installed on this computer", app.name))?;
    let mut command = Command::new(binary);
    command
        // Without the `\\?\` prefix `canonicalize` adds on Windows, which
        // not every program takes.
        .arg(dunce::simplified(journal))
        .args(document.map(dunce::simplified))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // `CREATE_NO_WINDOW`: a console program started from the window
        // gets no console window of its own.
        command.creation_flags(0x0800_0000);
    }
    super::spawn_reaped(&mut command)
        .map(drop)
        .map_err(|e| format!("couldn't open {}: {e}", app.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_is_looked_for_beside_us_then_installed_then_on_the_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let (exe_dir, local) = (root.join("bin"), root.join("Local"));
        let path = std::env::join_paths([root.join("one"), "relative".into(), root.join("two")])
            .expect("joined");
        for app in [LEDGELINE, INVOICER, REPORTER] {
            let exe = app.exe_file();
            let found = candidates(&app, Some(&exe_dir), Some(&local), Some(&path));
            assert_eq!(
                found,
                vec![
                    exe_dir.join(&exe),
                    local.join("Programs").join(app.install_folder).join(&exe),
                    root.join("one").join(&exe),
                    root.join("two").join(&exe),
                ],
                "a relative $PATH entry is skipped"
            );
            assert!(candidates(&app, None, None, None).is_empty());
            assert_eq!(exe.ends_with(".exe"), cfg!(windows));
        }
    }
}
