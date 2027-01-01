//! Protected books in ASIF images, the kind a current Mac's Disk Utility makes.
//!
//! Only `diskutil` makes and opens these, and **no agent or CI job may run
//! `diskutil`**. So the check of the real one is for a person to start:
//!
//! ```sh
//! just locked-books-check-asif
//! ```
//!
//! It makes two small images in a scratch folder, with a made-up password, and
//! touches no others. Every step runs even when one fails, so one run says all
//! there is to know. Each call has a time limit and says not to ask for a
//! password, so none can put up a box.
//!
//! `just locked-books-check` runs the same steps over a stand-in, which is how the
//! check itself is tested.
#![cfg(target_os = "macos")]

mod support {
    pub mod apps;
}

use std::io::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::{
    BooksHost, Hdiutil, Identity, LockError, LockedBooks, OpenBooks, Outcome, Page, Password,
    ProtectedBooks, StateName, UnlockError, Unlocked, Unlocker, finish_when_left,
};
use support::apps::{App, eventually, helper_command, stays};

/// The `diskutil` to check: set by `scripts/check-asif.sh` and by nothing else.
const DISKUTIL_ENV: &str = "LEDGELINE_ASIF_CHECK";
/// The scratch folder that script made, and removes.
const DIR_ENV: &str = "LEDGELINE_ASIF_CHECK_DIR";
/// Asks for the tests that attach real images.
const IMAGES_ENV: &str = "LEDGELINE_DISK_IMAGE_CHECK";
/// The scratch folder, for a child process.
const ROOT_ENV: &str = "LEDGELINE_TEST_ASIF_IMAGES";
/// Which `diskutil` this run uses, for the child processes: a file in the
/// scratch folder.
const DISKUTIL_NOTE: &str = "diskutil";
const HDIUTIL: &str = "/usr/bin/hdiutil";
/// Thrown away with the images.
const PASSWORD: &str = "throwaway \u{e9} & 'quoted' $HOME";
/// How long making an image may take.
const LIMIT: Duration = Duration::from_secs(60);
/// After this, what is left isn't tried: something is waiting for its limit
/// over and over.
const LONG_ENOUGH: Duration = Duration::from_secs(150);

fn password() -> Password {
    Password::new(PASSWORD.into())
}

fn tool_of(root: &Path) -> Hdiutil {
    let diskutil = std::fs::read_to_string(root.join(DISKUTIL_NOTE)).expect("noted");
    Hdiutil::system_with_diskutil(diskutil.into())
}

fn books_of(root: &Path, app: &'static str) -> LockedBooks {
    let world = root.to_path_buf();
    LockedBooks::new(
        root.join("state"),
        Arc::new(tool_of(root)),
        app,
        move |lease| helper_command("child_helper", ROOT_ENV, &world, lease),
    )
}

#[test]
fn child_app() {
    App::be(ROOT_ENV, |root| {
        books_of(root, "Ledgeline")
            .open(&root.join("Our Books.asif"), Some(&password()))
            .expect("opened")
    });
}

#[test]
fn child_helper() {
    support::apps::be_helper(ROOT_ENV, |root, lease| {
        finish_when_left(lease, &tool_of(root), Duration::from_secs(30));
    });
}

/// The images this run made.
struct Images {
    root: PathBuf,
    tool: Hdiutil,
    /// With a password.
    file: PathBuf,
    /// Without.
    plain: PathBuf,
}

impl Images {
    fn at(root: &Path) -> Self {
        let root = root.canonicalize().expect("a real path");
        Self {
            tool: tool_of(&root),
            file: root.join("Our Books.asif"),
            plain: root.join("No Password.asif"),
            root,
        }
    }

    fn books(&self) -> LockedBooks {
        books_of(&self.root, "Ledgeline")
    }

    fn open(&self, file: &Path, password: Option<&Password>) -> OpenBooks {
        self.books().open(file, password).expect("opened")
    }

    /// Those that are attached now. Never anybody else's.
    fn attached(&self) -> Vec<Unlocked> {
        let all = self.tool.unlocked().expect("listed");
        all.into_iter()
            .filter(|image| image.file.starts_with(&self.root))
            .collect()
    }

    fn is_unlocked(&self) -> bool {
        !self.attached().is_empty()
    }

    /// Eject what is left. Answers whether nothing is.
    fn eject_all(&self) -> bool {
        (0..20).any(|_| {
            for image in self.attached() {
                let _ = self.tool.lock(&image);
            }
            let clean = !self.is_unlocked();
            if !clean {
                std::thread::sleep(Duration::from_millis(500));
            }
            clean
        })
    }

    /// Make the image `file`.
    fn make(&self, file: &Path, encrypted: bool) {
        let program = std::fs::read_to_string(self.root.join(DISKUTIL_NOTE)).expect("noted");
        let mut child = Command::new(program)
            .args(["image", "--stdinpassphrase", "create"])
            .args(encrypted.then_some("--encrypt"))
            .args(["blank", "--format", "ASIF", "--size", "100m"])
            .args(["--volumeName", "LedgelineCheck"])
            .arg(file)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("it runs");
        let mut stdin = child.stdin.take().expect("piped");
        if encrypted {
            stdin.write_all(PASSWORD.as_bytes()).expect("written");
        }
        drop(stdin);
        let give_up = Instant::now() + LIMIT;
        let status = loop {
            if let Some(status) = child.try_wait().expect("asked") {
                break status;
            }
            if Instant::now() >= give_up {
                child.kill().expect("stopped");
                child.wait().expect("ends");
                panic!("it took too long");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(status.success() && file.exists(), "{status}");
    }
}

/// One of our apps, as far as opening books goes.
struct AnApp {
    protected: ProtectedBooks,
    has_books: Mutex<bool>,
}

impl BooksHost for AnApp {
    fn protected(&self) -> &ProtectedBooks {
        &self.protected
    }

    fn open_books(&self, main: &Path) -> Result<(), String> {
        std::fs::read_to_string(main).map_err(|error| error.to_string())?;
        *self.has_books.lock().expect("fine") = true;
        Ok(())
    }

    fn close_books(&self) -> Result<(), String> {
        *self.has_books.lock().expect("fine") = false;
        Ok(())
    }

    fn has_books(&self) -> bool {
        *self.has_books.lock().expect("fine")
    }
}

impl AnApp {
    fn new(images: &Images, name: &'static str) -> Self {
        let dirs = AppDirs::under(images.root.join("app"));
        Self {
            protected: ProtectedBooks::new(Some(books_of(&images.root, name)), &dirs),
            has_books: Mutex::default(),
        }
    }

    /// Open `file`, which is open already, and see that nothing is asked and the
    /// padlock is there.
    fn joins(&self, file: &Path) {
        assert_eq!(self.protected.ask_for(self, file), Ok(Page::Books));
        assert!(self.has_books());
        assert!(self.protected.can_lock(), "it has its padlock");
        assert_eq!(self.protected.status(self).state, StateName::Open);
    }
}

/// What `file` says about itself. It has to be locked.
fn says_locked(images: &Images, file: &Path) -> Identity {
    images.tool.identify(file).expect("identified")
}

/// Open `books`, write in them, lock them, and see that they are gone.
fn use_and_lock(images: &Images, open: &OpenBooks) {
    assert!(open.writable());
    let folder = open.folders()[0].clone();
    std::fs::write(folder.join("main.journal"), "; books\n").expect("saved");
    assert_eq!(open.lock(), Ok(()));
    assert!(!folder.exists() && !images.is_unlocked());
}

fn makes_them(images: &Images) {
    images.make(&images.file, true);
    images.make(&images.plain, false);
    // Some versions leave a new image open.
    assert!(images.eject_all());
}

fn says_if_there_is_a_password(images: &Images) {
    let locked = says_locked(images, &images.file);
    assert!(locked.needs_password && locked.id.is_some(), "{locked:?}");
    let plain = says_locked(images, &images.plain);
    assert!(!plain.needs_password, "{plain:?}");
}

fn right_password(images: &Images) {
    let open = images.open(&images.file, Some(&password()));
    assert!(open.password_proven());
    let inside = open.folders()[0].join("main.journal");
    assert_eq!(
        images
            .books()
            .file_holding(&inside)
            .expect("asked")
            .map(|held| held.path),
        Some(images.file.clone())
    );
    use_and_lock(images, &open);
}

fn wrong_password(images: &Images) {
    for wrong in ["nope", ""] {
        let given = Password::new(wrong.into());
        assert_eq!(
            images.books().open(&images.file, Some(&given)).map(|_| ()),
            Err(UnlockError::WrongPassword),
            "{wrong:?}"
        );
    }
    assert_eq!(
        images.books().open(&images.file, None).map(|_| ()),
        Err(UnlockError::NeedsPassword)
    );
    // The program itself doesn't ask, even when it isn't told of the password.
    assert_eq!(
        images.tool.unlock(&images.file, None),
        Err(UnlockError::NeedsPassword)
    );
    assert!(!images.is_unlocked());
}

fn no_password(images: &Images) {
    use_and_lock(images, &images.open(&images.plain, None));
}

fn already_open(images: &Images) {
    let theirs = images
        .tool
        .unlock(&images.file, Some(&password()))
        .expect("opened by hand");
    let open = images.open(&images.file, Some(&Password::new("nope".into())));
    assert_eq!(open.folders(), theirs.folders);
    assert!(!open.password_proven());
    drop(open);
    assert!(stays(|| images.is_unlocked()), "it was left as it was");
    assert_eq!(images.open(&images.file, None).lock(), Ok(()));
    assert!(!images.is_unlocked());
}

fn known_while_open(images: &Images) {
    for (file, given) in [(&images.file, Some(password())), (&images.plain, None)] {
        let locked = says_locked(images, file);
        assert_eq!(images.tool.id_in(file), locked.id, "while it is locked");
        let open = images.open(file, given.as_ref());
        println!(
            "NOTE    hdiutil isencrypted, while it is open: {:?}",
            images.tool.identify(file)
        );
        assert_eq!(images.tool.id_in(file), locked.id, "while it is open");
        assert_eq!(*open.identity(), locked);
        assert_eq!(*images.open(file, None).identity(), locked, "joined");
        use_and_lock(images, &open);
    }
}

/// Ledgeline has the books open, and Reporter or the Invoicer is started.
fn a_second_app(images: &Images) {
    let first = App::start("child_app", ROOT_ENV, &images.root);
    let folder = images.attached()[0].folders[0].clone();
    std::fs::write(folder.join("main.journal"), "; books\n").expect("saved");
    let second = AnApp::new(images, "Ledgeline Reporter");
    second.joins(&images.file);
    let locking = second.protected.lock(&second);
    assert!(matches!(locking, Outcome::Busy { .. }), "{locking:?}");
    first.quit();
    assert!(stays(|| images.is_unlocked()), "the second has it open");
    assert_eq!(second.protected.lock(&second), Outcome::Ok);
    assert!(!images.is_unlocked());
}

/// Finder has it open, and one of our apps is started.
fn opened_outside_our_apps(images: &Images) {
    let theirs = images
        .tool
        .unlock(&images.file, Some(&password()))
        .expect("opened by hand");
    std::fs::write(theirs.folders[0].join("main.journal"), "; books\n").expect("saved");
    let app = AnApp::new(images, "Ledgeline");
    app.joins(&images.file);
    drop(app);
    assert!(stays(|| images.is_unlocked()), "it was left as it was");

    // Handed a journal in it, as one of our apps hands over to another.
    let app = AnApp::new(images, "Ledgeline Invoicer");
    let main = theirs.folders[0].join("main.journal");
    app.protected
        .open_journal(&main, |at| app.open_books(at))
        .expect("opened");
    assert!(app.protected.can_lock());
    assert_eq!(app.protected.recent(&main), images.file);
    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert!(!images.is_unlocked());
}

/// Two things to know for later. Neither can fail the check.
fn renamed_or_held_by_others(images: &Images) {
    images
        .tool
        .unlock(&images.file, Some(&password()))
        .expect("opened by hand");
    let new = images.root.join("Renamed.asif");
    std::fs::rename(&images.file, &new).expect("renamed");
    let answer = images.books().open(&new, None).map(|_| "joined");
    std::fs::rename(&new, &images.file).expect("renamed back");
    println!("NOTE    renamed while it was open outside our apps: {answer:?}");
    assert!(images.eject_all());

    let theirs = std::fs::File::open(&images.file).expect("open");
    theirs.lock().expect("locked");
    let answer = images.books().open(&images.file, Some(&password()));
    println!(
        "NOTE    locked by another program: {:?}, and by itself {:?}",
        answer.map(|_| "opened"),
        images
            .tool
            .unlock(&images.file, Some(&password()))
            .map(|_| "opened")
    );
}

fn in_use(images: &Images) {
    let open = images.open(&images.file, Some(&password()));
    let path = open.folders()[0].join("märz 1.xlsx");
    std::fs::write(&path, "x").expect("saved");
    // `tail -f` holds it open, as a spreadsheet would.
    let mut tail = Command::new("/usr/bin/tail")
        .arg("-f")
        .arg(&path)
        .stdout(Stdio::null())
        .spawn()
        .expect("tail runs");
    let seen = eventually(|| !images.tool.holders(&images.attached()[0]).is_empty());
    let by_diskutil = images.attached()[0].instance.ends_with("#diskimages2");
    println!(
        "NOTE    {} ejects these images",
        if by_diskutil { "diskutil" } else { "hdiutil" }
    );
    let by_program = images.tool.lock(&images.attached()[0]);
    let answer = open.lock();
    tail.kill().expect("killed");
    tail.wait().expect("ends");
    assert!(seen, "lsof sees it");
    let named = |answer: &Result<(), LockError>| -> Vec<String> {
        match answer {
            Err(LockError::Busy(holders)) => {
                holders.iter().map(|one| one.program.clone()).collect()
            }
            other => panic!("{other:?}"),
        }
    };
    // The stand-in's images are served the older way, so `hdiutil` ejects them,
    // and that names nobody.
    let expected = if by_diskutil {
        vec!["tail"]
    } else {
        Vec::new()
    };
    assert_eq!(named(&by_program), expected, "by the program itself");
    assert_eq!(named(&answer), ["tail"]);
    use_and_lock(images, &open);
}

fn opens_again_at_once(images: &Images) {
    for _ in 0..3 {
        use_and_lock(images, &images.open(&images.file, Some(&password())));
    }
    // And while the helper of the one before is locking it.
    drop(images.open(&images.file, Some(&password())));
    let open = images.open(&images.file, Some(&password()));
    assert!(stays(|| open.folders()[0].is_dir()));
    use_and_lock(images, &open);
}

fn renamed(images: &Images) {
    let open = images.open(&images.file, Some(&password()));
    let new = images.root.join("Renamed.asif");
    std::fs::rename(&images.file, &new).expect("renamed");
    let locked = open.lock();
    drop(open);
    let again = catch_unwind(AssertUnwindSafe(|| {
        use_and_lock(images, &images.open(&new, Some(&password())));
    }));
    std::fs::rename(&new, &images.file).expect("renamed back");
    assert_eq!(locked, Ok(()));
    assert!(again.is_ok());
}

fn another_ending(images: &Images) {
    for (from, given) in [(&images.file, Some(password())), (&images.plain, None)] {
        let copy = from.with_extension("dmg");
        std::fs::copy(from, &copy).expect("copied");
        if given.is_some() {
            let wrong = Password::new("nope".into());
            assert_eq!(
                images.books().open(&copy, Some(&wrong)).map(|_| ()),
                Err(UnlockError::WrongPassword)
            );
        }
        use_and_lock(images, &images.open(&copy, given.as_ref()));
    }
}

fn killed_app(images: &Images) {
    let first = App::start("child_app", ROOT_ENV, &images.root);
    let second = App::start("child_app", ROOT_ENV, &images.root);
    first.quit();
    assert!(stays(|| images.is_unlocked()), "the other has it open");
    second.kill();
    assert!(eventually(|| !images.is_unlocked()));
    // The books open again after that.
    use_and_lock(images, &images.open(&images.file, Some(&password())));
}

/// Something to know for later. It can't fail the check.
fn whether_hdiutil_ejects_it(images: &Images) {
    let open = images.open(&images.file, Some(&password()));
    let attached = images.attached();
    let disk = attached[0].instance.split('#').next().unwrap_or_default();
    let output = Command::new(HDIUTIL)
        .args(["detach", disk])
        .stdin(Stdio::null())
        .output()
        .expect("hdiutil runs");
    let gone = (0..60).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        !images.is_unlocked()
    });
    println!(
        "NOTE    hdiutil detach on an ASIF image: {}, and the image is {}. It said: {}{}",
        output.status,
        if gone { "gone" } else { "still there" },
        String::from_utf8_lossy(&output.stdout).trim(),
        String::from_utf8_lossy(&output.stderr).trim(),
    );
    drop(open);
}

type Step = (&'static str, fn(&Images));

const STEPS: [Step; 16] = [
    ("two images are made", makes_them),
    (
        "each says if it needs a password",
        says_if_there_is_a_password,
    ),
    ("the right password opens it, and it locks", right_password),
    (
        "a wrong, empty or missing password is refused",
        wrong_password,
    ),
    ("one without a password just opens", no_password),
    ("one that is already open is left open", already_open),
    (
        "it says the same about itself while it is open",
        known_while_open,
    ),
    ("a second app joins it, with nothing asked", a_second_app),
    (
        "one opened outside our apps is joined too",
        opened_outside_our_apps,
    ),
    (
        "renaming it then, and a lock on it, are tried",
        renamed_or_held_by_others,
    ),
    ("one in use names the program, and stays open", in_use),
    (
        "it opens again right after it was locked",
        opens_again_at_once,
    ),
    ("renaming it while it is open changes nothing", renamed),
    ("it opens under another ending, .dmg", another_ending),
    ("it locks after its app is killed", killed_app),
    ("hdiutil's own eject is tried", whether_hdiutil_ejects_it),
];

/// Every step on images in `root`, made and opened with `diskutil`. Answers what
/// failed.
fn check(root: &Path, diskutil: &Path) -> Vec<&'static str> {
    std::fs::write(
        root.join(DISKUTIL_NOTE),
        diskutil.to_str().expect("a plain path"),
    )
    .expect("noted");
    let images = Images::at(root);
    let began = Instant::now();
    let mut failed = Vec::new();
    for (what, step) in STEPS {
        if began.elapsed() > LONG_ENOUGH || failed.first() == Some(&STEPS[0].0) {
            println!("SKIPPED {what}");
            failed.push(what);
            continue;
        }
        let at = Instant::now();
        let done = catch_unwind(AssertUnwindSafe(|| step(&images))).is_ok();
        let clean = images.eject_all();
        let ok = done && clean;
        println!(
            "{} {what} ({:.1} s)",
            if ok { "ok     " } else { "FAILED " },
            at.elapsed().as_secs_f32()
        );
        if !clean {
            println!("        an image couldn't be ejected. Eject \"LedgelineCheck\" in Finder.");
        }
        if !ok {
            failed.push(what);
        }
    }
    println!("{:.0} s in all", began.elapsed().as_secs_f32());
    failed
}

/// The real `diskutil`. For a person to start, through `scripts/check-asif.sh`.
#[test]
fn asif_images_open_and_lock() {
    let (Some(diskutil), Some(root)) = (std::env::var_os(DISKUTIL_ENV), std::env::var_os(DIR_ENV))
    else {
        eprintln!("skipped: a person runs this, with `just locked-books-check-asif`");
        return;
    };
    assert_eq!(
        check(Path::new(&root), Path::new(&diskutil)),
        Vec::<&str>::new()
    );
}

/// What `scripts/check-asif.sh` runs last, also after a Ctrl-C.
#[test]
fn eject_what_the_check_left() {
    if let Some(root) = std::env::var_os(DIR_ENV)
        && Path::new(&root).join(DISKUTIL_NOTE).exists()
    {
        assert!(Images::at(Path::new(&root)).eject_all());
    }
}

#[test]
fn the_check_works_on_a_stand_in() {
    if std::env::var_os(IMAGES_ENV).is_none() {
        eprintln!("skipped: set {IMAGES_ENV}=1 to attach real disk images");
        return;
    }
    let dir = tempfile::tempdir().expect("a scratch folder");
    let stand_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/diskutil-stand-in.sh");
    assert_eq!(check(dir.path(), &stand_in), Vec::<&str>::new());
}
