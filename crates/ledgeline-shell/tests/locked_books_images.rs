//! Protected books in real Mac disk images, through the real `hdiutil`.
//!
//! Opt-in, because it attaches disks to the Mac it runs on (Finder shows them
//! for a moment) and the Nix sandbox doesn't allow it:
//!
//! ```sh
//! just locked-books-check
//! ```
//!
//! Every image is made here, in a scratch folder, and is a few megabytes of
//! nothing. Each test ejects what it attached, also when it fails, and touches no
//! other disk.
#![cfg(target_os = "macos")]

mod support {
    pub mod apps;
}

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use ledgeline_core::main_journal::{main_journal, standalone_journals};
use ledgeline_core::vault::LocalVault;
use ledgeline_shell::locked_books::{
    Hdiutil, LockError, LockedBooks, Password, UnlockError, Unlocked, Unlocker, finish_when_left,
};
use support::apps::{App, eventually, helper_command, stays};
use tempfile::TempDir;

const OPT_IN: &str = "LEDGELINE_DISK_IMAGE_CHECK";
const HDIUTIL: &str = "/usr/bin/hdiutil";
/// Thrown away with the image.
const PASSWORD: &str = "throwaway \u{e9} & 'quoted' $HOME";
/// The scratch folder, for a child process.
const ROOT_ENV: &str = "LEDGELINE_TEST_DISK_IMAGES";

/// A scratch folder of images. Dropping it ejects them.
struct Images {
    dir: TempDir,
}

impl Images {
    /// `None` when these tests weren't asked for.
    fn new() -> Option<Self> {
        if std::env::var_os(OPT_IN).is_none() {
            eprintln!("skipped: set {OPT_IN}=1 to attach real disk images");
            return None;
        }
        Some(Self {
            dir: tempfile::tempdir().expect("a scratch folder"),
        })
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().expect("a real path")
    }

    /// Make an image called `name`. `encrypted` gives it [`PASSWORD`].
    fn make(&self, name: &str, encrypted: bool, args: &[&str]) -> PathBuf {
        let file = self.root().join(name);
        let mut create = args.to_vec();
        if !args.contains(&"convert") {
            create.splice(
                0..0,
                ["create", "-size", "12m", "-volname", "LedgelineTest"],
            );
        }
        self.hdiutil(&create, encrypted, &file);
        file
    }

    /// A copy of `from` in another format.
    fn convert(&self, from: &Path, name: &str, format: &str) -> PathBuf {
        let from = from.to_str().expect("UTF-8");
        self.make(name, false, &["convert", from, "-format", format, "-o"])
    }

    fn hdiutil(&self, args: &[&str], encrypted: bool, file: &Path) {
        let mut child = Command::new(HDIUTIL)
            .args(args)
            .args(["-quiet"].iter().filter(|_| !args.contains(&"-o")))
            .args(
                ["-encryption", "AES-256", "-stdinpass"]
                    .iter()
                    .filter(|_| encrypted),
            )
            .arg(file)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("hdiutil runs");
        let mut stdin = child.stdin.take().expect("piped");
        if encrypted {
            stdin
                .write_all(format!("{PASSWORD}\0").as_bytes())
                .expect("written");
        }
        drop(stdin);
        assert!(child.wait().expect("ends").success(), "{args:?}");
    }

    /// The images of this folder that are attached: never anybody else's.
    fn attached(&self) -> Vec<Unlocked> {
        let root = self.root();
        Hdiutil::without_diskutil()
            .unlocked()
            .expect("listed")
            .into_iter()
            .filter(|image| image.file.starts_with(&root))
            .collect()
    }

    fn is_unlocked(&self) -> bool {
        !self.attached().is_empty()
    }

    fn books(&self, app: &'static str) -> LockedBooks {
        books_at(&self.root(), app)
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        for image in self.attached() {
            let disk = image.instance.split('#').next().unwrap_or_default();
            let _ = Command::new(HDIUTIL)
                .args(["detach", "-force", disk])
                .stderr(Stdio::null())
                .status();
        }
        // The helper of a test that dropped its books may be ejecting one now.
        // The eject above then fails at once, and the image goes a moment later.
        assert!(
            std::thread::panicking() || eventually(|| !self.is_unlocked()),
            "every image was ejected"
        );
    }
}

fn password() -> Password {
    Password::new(PASSWORD.into())
}

fn books_at(root: &Path, app: &'static str) -> LockedBooks {
    let world = root.to_path_buf();
    LockedBooks::new(
        root.join("state"),
        Arc::new(Hdiutil::without_diskutil()),
        app,
        move |lease| helper_command("child_helper", ROOT_ENV, &world, lease),
    )
}

#[test]
fn child_app() {
    App::be(ROOT_ENV, |root| {
        books_at(root, "Ledgeline")
            .open(&root.join("Our Books.dmg"), Some(&password()))
            .expect("opened")
    });
}

#[test]
fn child_helper() {
    support::apps::be_helper(ROOT_ENV, |_root, lease| {
        finish_when_left(lease, &Hdiutil::without_diskutil(), Duration::from_secs(30));
    });
}

/// Every kind people can bring, but ASIF.
#[test]
fn every_kind_of_image_opens_and_locks() {
    let Some(images) = Images::new() else { return };
    let plain = images.make("none.dmg", false, &["-fs", "APFS"]);
    let cases = [
        (images.make("apfs.dmg", true, &["-fs", "APFS"]), true, true),
        (images.make("hfs.dmg", true, &["-fs", "HFS+"]), true, true),
        (
            images.make("a.sparseimage", true, &["-fs", "APFS", "-type", "SPARSE"]),
            true,
            true,
        ),
        (
            images.make("h.sparseimage", true, &["-fs", "HFS+", "-type", "SPARSE"]),
            true,
            true,
        ),
        (
            images.make(
                "a.sparsebundle",
                true,
                &["-fs", "APFS", "-type", "SPARSEBUNDLE"],
            ),
            true,
            true,
        ),
        (images.convert(&plain, "udzo.dmg", "UDZO"), false, false),
        (images.convert(&plain, "ulfo.dmg", "ULFO"), false, false),
        (images.convert(&plain, "udro.dmg", "UDRO"), false, false),
        (plain, false, true),
    ];
    let books = images.books("Ledgeline");
    for (file, encrypted, writable) in cases {
        let shown = file.display();
        let tool = Hdiutil::without_diskutil();
        let identity = tool.identify(&file).expect("identified");
        assert_eq!(tool.id_in(&file), identity.id, "{shown}");
        assert_eq!(identity.needs_password, encrypted, "{shown}");
        assert_eq!(identity.id.is_some(), encrypted, "{shown}");
        let given = encrypted.then(password);
        let open = books.open(&file, given.as_ref()).expect("opened");
        assert_eq!(open.writable(), writable, "{shown}");
        assert_eq!(open.password_proven(), encrypted, "{shown}");
        let joined = books.open(&file, None).expect("joined");
        assert_eq!(*joined.identity(), identity, "{shown}, while it is open");
        assert_eq!(joined.writable(), writable, "{shown}, while it is open");
        drop(joined);
        let [folder] = open.folders() else {
            panic!("{shown}: {:?}", open.folders())
        };
        assert!(folder.starts_with("/Volumes") && folder.is_dir(), "{shown}");
        let saved = std::fs::write(folder.join("main.journal"), "; books\n");
        assert_eq!(saved.is_ok(), writable, "{shown}: {saved:?}");
        assert_eq!(
            books
                .file_holding(folder)
                .expect("asked")
                .map(|held| held.path),
            Some(file.clone())
        );
        assert_eq!(open.lock(), Ok(()), "{shown}");
        assert!(!images.is_unlocked(), "{shown}");
        assert!(!folder.exists(), "{shown}");
    }
}

#[test]
fn wrong_passwords_and_wrong_files_say_so() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    let books = images.books("Ledgeline");
    let refusal = |file: &Path, given: Option<&Password>| books.open(file, given).map(|_| ());
    assert_eq!(
        refusal(&file, Some(&Password::new("nope".into()))),
        Err(UnlockError::WrongPassword)
    );
    assert_eq!(
        refusal(&file, Some(&Password::new(String::new()))),
        Err(UnlockError::WrongPassword)
    );
    assert_eq!(refusal(&file, None), Err(UnlockError::NeedsPassword));
    // The tool itself never asks, even if it is not told of the password.
    assert_eq!(
        Hdiutil::without_diskutil().unlock(&file, None),
        Err(UnlockError::NeedsPassword)
    );
    let not_one = images.root().join("notes.dmg");
    std::fs::write(&not_one, "just text").expect("a file");
    assert_eq!(refusal(&not_one, None), Err(UnlockError::NotRecognized));
    // An ASIF image by its first bytes, whatever its name says.
    let asif = images.root().join("a.dmg");
    std::fs::write(&asif, [b"shdw".as_slice(), &[0; 4096]].concat()).expect("a file");
    assert_eq!(refusal(&asif, None), Err(UnlockError::Unsupported));
    assert!(!images.is_unlocked());
}

#[test]
fn what_finder_unlocked_is_joined_and_left_alone() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    images.hdiutil(
        &["attach", "-stdinpass"],
        false,
        &images.make("other.dmg", false, &["-fs", "APFS"]),
    );
    let theirs = Hdiutil::without_diskutil()
        .unlock(&file, Some(&password()))
        .expect("attached by hand");
    let open = images
        .books("Ledgeline")
        .open(&file, Some(&Password::new("nope".into())))
        .expect("joined");
    assert_eq!(open.folders(), theirs.folders);
    assert!(!open.password_proven());
    drop(open);
    assert!(stays(|| images.attached().len() == 2));
}

/// Attached by hand, then renamed, and named in more than one way.
#[test]
fn a_file_open_elsewhere_is_joined_whatever_it_is_called_now() {
    let Some(images) = Images::new() else { return };
    let tool = Hdiutil::without_diskutil();
    let books = images.books("Ledgeline");
    for (kind, from, to) in [
        ("UDIF", "b.dmg", "Renamed.dmg"),
        ("SPARSEBUNDLE", "c.sparsebundle", "Renamed.sparsebundle"),
    ] {
        let file = images.make(from, true, &["-fs", "APFS", "-type", kind]);
        let identity = tool.identify(&file).expect("identified");
        let theirs = tool.unlock(&file, Some(&password())).expect("attached");
        assert_eq!(tool.identify(&file), Err(UnlockError::InUse), "{from}");
        let joins = |name: &Path| {
            let open = books.open(name, None).expect("joined");
            assert_eq!(open.folders(), theirs.folders, "{}", name.display());
            assert_eq!(*open.identity(), identity, "{}", name.display());
        };
        joins(&file);
        joins(&images.root().join(from.to_uppercase()));
        let link = images.root().join(format!("link-{from}"));
        std::os::unix::fs::symlink(&file, &link).expect("linked");
        joins(&link);
        let renamed = images.root().join(to);
        std::fs::rename(&file, &renamed).expect("renamed");
        joins(&renamed);
        assert_eq!(
            books
                .file_holding(&theirs.folders[0])
                .expect("asked")
                .map(|held| held.path),
            Some(renamed)
        );
        assert!(images.is_unlocked(), "it was left as it was");
    }
}

/// As a sync tool that is writing it does.
#[test]
fn a_file_another_program_has_locked_is_in_use() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    let books = images.books("Ledgeline");
    let answer = |given: Option<&Password>| books.open(&file, given).map(|_| ());
    let theirs = std::fs::File::open(&file).expect("open");
    theirs.lock().expect("locked");
    assert_eq!(answer(Some(&password())), Err(UnlockError::InUse));
    assert_eq!(
        Hdiutil::without_diskutil().unlock(&file, Some(&password())),
        Err(UnlockError::InUse)
    );
    drop(theirs);
    assert_eq!(answer(None), Err(UnlockError::NeedsPassword));
    assert_eq!(answer(Some(&password())), Ok(()));
}

/// Quitting and opening again at once, and locking and unlocking at once: the
/// helper may be ejecting the file at that very moment.
#[test]
fn a_file_opens_again_right_after_it_was_locked() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    let books = images.books("Ledgeline");
    let open = || {
        let open = books.open(&file, Some(&password())).expect("opened");
        let note = open.folders()[0].join("main.journal");
        std::fs::write(note, "; books\n").expect("saved");
        open
    };
    for round in 0..5_u64 {
        let first = open();
        assert_eq!(first.lock(), Ok(()));
        let second = open();
        drop((first, second));
        // Somewhere in the helper's eject.
        std::thread::sleep(Duration::from_millis(60 * round));
        let third = open();
        assert!(stays(
            || images.attached().len() == 1 && third.folders()[0].is_dir()
        ));
    }
}

/// As Finder's eject button would, at different points of our own eject and
/// unlock.
#[test]
fn an_eject_by_somebody_else_is_no_trouble() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    let books = images.books("Ledgeline");
    let eject = |after: u64| {
        let attached = images.attached();
        let disk = attached[0].instance.split('#').next().unwrap_or_default();
        let eject = Command::new(HDIUTIL)
            .args(["detach", disk])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("hdiutil runs");
        std::thread::sleep(Duration::from_millis(after));
        eject
    };
    for after in [0, 40, 80, 120, 160, 200] {
        let open = books.open(&file, Some(&password())).expect("opened");
        let mut theirs = eject(after);
        assert_eq!(open.lock(), Ok(()), "{after} ms in");
        assert!(!images.is_unlocked(), "{after} ms in");
        theirs.wait().expect("ends");
    }
    let mut open = books.open(&file, Some(&password())).expect("opened");
    for _ in 0..6 {
        let folder = open.folders()[0].clone();
        let mut theirs = eject(0);
        assert!(eventually(|| !folder.exists()));
        // The disk is still listed now, without its folder.
        open = books.open(&file, Some(&password())).expect("opened again");
        assert!(stays(|| open.folders()[0].is_dir()));
        theirs.wait().expect("ends");
    }
    assert_eq!(open.lock(), Ok(()));
}

#[test]
fn a_file_in_use_is_named_and_never_forced() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    let open = images
        .books("Ledgeline")
        .open(&file, Some(&password()))
        .expect("opened");
    let path = open.folders()[0].join("märz 1.xlsx");
    std::fs::write(&path, "x").expect("a file");
    // `tail -f` holds it open, as a spreadsheet would.
    let mut tail = Command::new("/usr/bin/tail")
        .arg("-f")
        .arg(&path)
        .stdout(Stdio::null())
        .spawn()
        .expect("tail runs");
    let tool = Hdiutil::without_diskutil();
    assert!(eventually(|| {
        !tool.holders(&images.attached()[0]).is_empty()
    }));
    let answer = open.lock();
    tail.kill().expect("killed");
    tail.wait().expect("ends");
    let Err(LockError::Busy(holders)) = answer else {
        panic!("{answer:?}")
    };
    let [holder] = holders.as_slice() else {
        panic!("{holders:?}")
    };
    assert_eq!(holder.program, "tail");
    assert_eq!(holder.paths, [path]);
    assert_eq!(open.lock(), Ok(()));
    assert!(!images.is_unlocked());
}

#[test]
fn killing_the_last_app_locks_the_books() {
    let Some(images) = Images::new() else { return };
    images.make("Our Books.dmg", true, &["-fs", "APFS"]);
    let root = images.root();
    let first = App::start("child_app", ROOT_ENV, &root);
    let second = App::start("child_app", ROOT_ENV, &root);
    first.quit();
    assert!(stays(|| images.is_unlocked()));
    second.kill();
    assert!(eventually(|| !images.is_unlocked()));
}

#[test]
fn the_main_journal_is_found_in_a_folder_dragged_in() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    let open = images
        .books("Ledgeline")
        .open(&file, Some(&password()))
        .expect("opened");
    let folder = &open.folders()[0];
    let books = folder.join("Books/2026");
    std::fs::create_dir_all(&books).expect("a folder");
    std::fs::write(
        folder.join("Books/ours.journal"),
        "include 2026/jan.journal\n",
    )
    .expect("a file");
    std::fs::write(
        books.join("jan.journal"),
        "2026-01-01 Opening\n    assets:cash  1\n    equity\n",
    )
    .expect("a file");
    let found = main_journal(&standalone_journals(&LocalVault::new(folder)));
    assert_eq!(
        found.map(|path| path.to_string()).as_deref(),
        Some("Books/ours.journal")
    );
}

/// The file's own permissions make it read-only too, not just its format.
#[test]
fn a_file_that_cant_be_written_opens_read_only() {
    let Some(images) = Images::new() else { return };
    let file = images.make("b.dmg", true, &["-fs", "APFS"]);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).expect("set");
    let open = images
        .books("Ledgeline")
        .open(&file, Some(&password()))
        .expect("opened");
    assert!(!open.writable());
}
