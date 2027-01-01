//! Protected books shared by several processes, over a stand-in for the tool
//! that unlocks them. Each "app" and "helper" here is this test program, started
//! again with one test named. `locked_books_images.rs` does the same with real
//! disk images.
#![cfg(unix)]

mod support {
    pub mod apps;
}

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ledgeline_shell::locked_books::{
    Holder, Identity, LockError, LockedBooks, Password, ToolError, UnlockError, Unlocked, Unlocker,
    finish_when_left,
};
use support::apps::{App, eventually, helper_command, stays};
use tempfile::TempDir;

const PASSWORD: &str = "four unrelated words";
/// The folder the stand-in works in, for a child process.
const STATE_ENV: &str = "LEDGELINE_TEST_LOCKED_BOOKS";
/// How long a helper here goes on trying.
const PATIENCE: Duration = Duration::from_secs(5);

/// A tool whose whole world is a folder, so every process sees the same: a file
/// `unlocked` for each unlocked one, holding its instance.
#[derive(Debug, Clone)]
struct FakeTool {
    at: PathBuf,
}

impl FakeTool {
    fn note(&self, file: &Path) -> PathBuf {
        let name = file.file_name().expect("a name").to_string_lossy();
        self.at.join(format!("{name}.unlocked"))
    }

    /// Unlock it as Finder would: behind our back.
    fn unlock_elsewhere(&self, file: &Path) {
        let mut count = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.at.join("count"))
            .expect("counted");
        count.write_all(b".").expect("counted");
        let instance = count.metadata().expect("counted").len();
        std::fs::write(self.note(file), format!("{}\n{instance}", file.display()))
            .expect("unlocked");
    }

    fn set(&self, name: &str) {
        std::fs::write(self.at.join(name), "").expect("set");
    }

    fn unset(&self, name: &str) {
        std::fs::remove_file(self.at.join(name)).expect("unset");
    }

    fn is(&self, name: &str) -> bool {
        self.at.join(name).exists()
    }
}

impl Unlocker for FakeTool {
    fn identify(&self, file: &Path) -> Result<Identity, UnlockError> {
        // As the real one.
        if self.is("in-use") || self.note(file).exists() {
            return Err(UnlockError::InUse);
        }
        Ok(Identity {
            id: Some("61A98545".into()),
            needs_password: !self.is("no-password"),
        })
    }

    fn id_in(&self, _file: &Path) -> Option<String> {
        Some("61A98545".into())
    }

    fn unlocked(&self) -> Result<Vec<Unlocked>, ToolError> {
        // An eject somebody else began: the folders go first, then the rest.
        if self.is("leaving-soon") {
            std::fs::rename(self.at.join("leaving-soon"), self.at.join("leaving")).expect("set");
        } else if self.is("leaving") {
            self.unset("leaving");
            std::fs::remove_file(self.at.join("Our Books.dmg.unlocked")).expect("ejected");
        }
        Ok(std::fs::read_dir(&self.at)
            .expect("the world")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".unlocked"))
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .map(|text| {
                let (file, instance) = text.split_once('\n').expect("two lines");
                Unlocked {
                    file: file.into(),
                    instance: instance.into(),
                    folders: if self.is("no-folders") || self.is("leaving") {
                        Vec::new()
                    } else {
                        vec![self.at.join("inside")]
                    },
                    writable: true,
                    needs_password: !self.is("no-password"),
                }
            })
            .collect())
    }

    fn unlock(&self, file: &Path, password: Option<&Password>) -> Result<Unlocked, UnlockError> {
        if self.is("leaving") {
            return Err(UnlockError::Failed("no mountable file systems".into()));
        }
        let listed = || {
            let all = self.unlocked().expect("listed");
            all.into_iter().find(|books| books.file == file)
        };
        // As the real one: already unlocked is a success, whatever the password.
        if let Some(books) = listed() {
            return Ok(books);
        }
        if self.is("slow") {
            self.set("unlocking");
            std::thread::sleep(Duration::from_secs(120));
        }
        if !self.is("no-password") && password.is_none_or(|given| given.expose() != PASSWORD) {
            return Err(UnlockError::WrongPassword);
        }
        self.unlock_elsewhere(file);
        if self.is("confused") {
            return Err(UnlockError::Failed("it stopped making sense".into()));
        }
        listed().ok_or(UnlockError::Missing)
    }

    fn lock(&self, books: &Unlocked) -> Result<(), LockError> {
        if self.is("busy") {
            return Err(LockError::Busy(Vec::new()));
        }
        if self.is("busy-by-name") {
            return Err(LockError::Busy(vec![Holder {
                program: "perl".into(),
                ..Holder::default()
            }]));
        }
        std::fs::remove_file(self.note(&books.file))
            .map_err(|error| LockError::Failed(error.to_string()))
    }

    fn holders(&self, _books: &Unlocked) -> Vec<Holder> {
        if self.is("busy-by-name") {
            return Vec::new();
        }
        vec![Holder {
            program: "Microsoft Excel".into(),
            paths: vec![self.at.join("inside/march.xlsx")],
            process: None,
        }]
    }
}

/// One Mac: a protected file, the tool's world, and the apps' data folder.
struct Mac {
    dir: TempDir,
    tool: FakeTool,
    file: PathBuf,
}

impl Mac {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let root = dir.path().canonicalize().expect("a real path");
        std::fs::create_dir(root.join("tool")).expect("a folder");
        let file = root.join("Our Books.dmg");
        std::fs::write(&file, "locked").expect("a file");
        Self {
            tool: FakeTool {
                at: root.join("tool"),
            },
            file,
            dir,
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().expect("a real path")
    }

    fn state(&self) -> PathBuf {
        self.root().join("data/locked-books")
    }

    fn books(&self, app: &'static str) -> LockedBooks {
        books_at(&self.root(), app)
    }

    fn password(&self) -> Password {
        Password::new(PASSWORD.into())
    }

    fn is_unlocked(&self) -> bool {
        !self.tool.unlocked().expect("listed").is_empty()
    }

    /// Another process with the books open.
    fn app(&self) -> App {
        App::start("child_app", STATE_ENV, &self.root())
    }

    /// Nothing is left that says anybody has the books open.
    fn is_tidy(&self) -> bool {
        std::fs::read_dir(self.state()).is_ok_and(|mut entries| entries.next().is_none())
    }
}

fn books_at(root: &Path, app: &'static str) -> LockedBooks {
    let world = root.to_path_buf();
    LockedBooks::new(
        root.join("data/locked-books"),
        Arc::new(FakeTool {
            at: root.join("tool"),
        }),
        app,
        move |lease| helper_command("child_helper", STATE_ENV, &world, lease),
    )
}

/// The app half of the tests below.
#[test]
fn child_app() {
    App::be(STATE_ENV, |root| {
        books_at(root, "Ledgeline Invoicer")
            .open(
                &root.join("Our Books.dmg"),
                Some(&Password::new(PASSWORD.into())),
            )
            .expect("opened")
    });
}

/// The helper half.
#[test]
fn child_helper() {
    support::apps::be_helper(STATE_ENV, |root, lease| {
        let tool = FakeTool {
            at: root.join("tool"),
        };
        finish_when_left(lease, &tool, PATIENCE);
    });
}

#[test]
fn quitting_locks_what_was_unlocked() {
    let mac = Mac::new();
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    assert_eq!(open.file(), mac.file);
    assert_eq!(open.folders(), [mac.tool.at.join("inside")]);
    assert!(open.writable() && open.password_proven());
    assert!(stays(|| mac.is_unlocked()));
    drop(open);
    assert!(eventually(|| !mac.is_unlocked()));
    assert!(eventually(|| mac.is_tidy()));
}

#[test]
fn a_wrong_or_missing_password_leaves_nothing_behind() {
    let mac = Mac::new();
    let books = mac.books("Ledgeline");
    assert_eq!(
        books
            .open(&mac.file, Some(&Password::new("nope".into())))
            .map(|_| ()),
        Err(UnlockError::WrongPassword)
    );
    assert_eq!(
        books.open(&mac.file, None).map(|_| ()),
        Err(UnlockError::NeedsPassword)
    );
    assert_eq!(
        books.open(&mac.root().join("gone.dmg"), None).map(|_| ()),
        Err(UnlockError::Missing)
    );
    assert!(!mac.is_unlocked());
    assert!(eventually(|| mac.is_tidy()));
}

#[test]
fn a_file_with_no_password_just_opens() {
    let mac = Mac::new();
    mac.tool.set("no-password");
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, None)
        .expect("opened");
    assert!(!open.password_proven());
    drop(open);
    assert!(eventually(|| !mac.is_unlocked()));
}

/// Any password "fits" a file with none, so none is worth remembering.
#[test]
fn a_password_for_a_file_with_none_is_not_proven() {
    let mac = Mac::new();
    mac.tool.set("no-password");
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    assert!(!open.password_proven());
}

/// It said it failed, but the file did come open.
#[test]
fn what_a_failed_unlock_left_open_is_locked() {
    let mac = Mac::new();
    mac.tool.set("confused");
    let opened = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()));
    assert!(matches!(opened, Err(UnlockError::Failed(_))));
    assert!(eventually(|| !mac.is_unlocked()));
}

#[test]
fn a_file_with_nothing_in_it_is_locked_again() {
    let mac = Mac::new();
    mac.tool.set("no-folders");
    let opened = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()));
    assert_eq!(opened.map(|_| ()), Err(UnlockError::NotRecognized));
    assert!(!mac.is_unlocked());
}

#[test]
fn what_somebody_else_unlocked_is_joined_and_left_alone() {
    let mac = Mac::new();
    mac.tool.unlock_elsewhere(&mac.file);
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&Password::new("nope".into())))
        .expect("joined");
    assert!(!open.password_proven(), "nothing checked it");
    assert!(open.identity().needs_password && open.identity().id.is_some());
    drop(open);
    assert!(eventually(|| mac.is_tidy()), "the helper has finished");
    assert!(mac.is_unlocked());
}

#[test]
fn a_file_another_program_is_using_is_tried_for_a_while() {
    let mac = Mac::new();
    mac.tool.set("in-use");
    let open = |given: &Password| mac.books("Ledgeline").open(&mac.file, Some(given));
    assert_eq!(
        open(&mac.password()).map(|_| ()),
        Err(UnlockError::InUse),
        "it says so, and doesn't call the password wrong"
    );
    assert!(!mac.is_unlocked() && eventually(|| mac.is_tidy()));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            mac.tool.unset("in-use");
        });
        assert!(open(&mac.password()).expect("opened").password_proven());
    });
}

/// Ejected in Finder while the app had it, then opened there again.
/// The tool would answer with a disk that is about to go, or fail over it.
#[test]
fn a_file_that_is_being_ejected_is_opened_afresh() {
    let mac = Mac::new();
    mac.tool.unlock_elsewhere(&mac.file);
    mac.tool.set("leaving-soon");
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    assert!(open.password_proven());
    assert!(mac.is_unlocked());
    drop(open);
    assert!(eventually(|| !mac.is_unlocked()), "it was ours to lock");
}

#[test]
fn what_was_unlocked_again_by_somebody_else_is_left_alone() {
    let mac = Mac::new();
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    mac.tool
        .lock(&mac.tool.unlocked().expect("listed")[0])
        .expect("ejected");
    mac.tool.unlock_elsewhere(&mac.file);
    drop(open);
    assert!(eventually(|| mac.is_tidy()));
    assert!(mac.is_unlocked());
}

#[test]
fn the_last_of_two_apps_locks_and_only_the_last() {
    let mac = Mac::new();
    let ledgeline = mac.app();
    let invoicer = mac.app();
    assert!(mac.is_unlocked());
    ledgeline.quit();
    assert!(stays(|| mac.is_unlocked()), "the other still has them open");
    invoicer.quit();
    assert!(eventually(|| !mac.is_unlocked()));
    assert!(eventually(|| mac.is_tidy()));
}

#[test]
fn an_app_that_is_killed_still_locks() {
    let mac = Mac::new();
    let app = mac.app();
    assert!(mac.is_unlocked());
    app.kill();
    assert!(eventually(|| !mac.is_unlocked()));
    assert!(eventually(|| mac.is_tidy()));
}

#[test]
fn killing_two_at_once_still_locks() {
    let mac = Mac::new();
    let apps = [mac.app(), mac.app()];
    apps.into_iter().for_each(App::kill);
    assert!(eventually(|| !mac.is_unlocked()));
}

/// The helper is killed too, so the next app to start does it.
#[test]
fn a_later_start_locks_what_was_abandoned() {
    let mac = Mac::new();
    let app = mac.app();
    app.kill_helper();
    app.kill();
    assert!(stays(|| mac.is_unlocked()), "nobody is left to lock them");
    mac.books("Ledgeline").lock_abandoned();
    assert!(!mac.is_unlocked());
    assert!(mac.is_tidy());
}

#[test]
fn a_start_leaves_what_is_in_use() {
    let mac = Mac::new();
    let app = mac.app();
    mac.books("Ledgeline").lock_abandoned();
    assert!(mac.is_unlocked());
    app.quit();
    assert!(eventually(|| !mac.is_unlocked()));
}

/// The books come open after the app that asked is gone: only the note it made
/// first says they were ours.
#[test]
fn an_app_killed_while_unlocking_still_locks() {
    let mac = Mac::new();
    mac.tool.set("slow");
    let app = App::start_only("child_app", STATE_ENV, &mac.root());
    assert!(eventually(|| mac.tool.is("unlocking")));
    app.kill();
    mac.tool.unlock_elsewhere(&mac.file);
    assert!(eventually(|| !mac.is_unlocked()));
}

#[test]
fn the_helper_waits_for_a_program_that_is_finishing() {
    let mac = Mac::new();
    mac.tool.set("busy");
    let app = mac.app();
    app.quit();
    assert!(stays(|| mac.is_unlocked()));
    mac.tool.unset("busy");
    assert!(eventually(|| !mac.is_unlocked()));
}

#[test]
fn a_helper_gives_up_and_the_next_start_finishes() {
    let mac = Mac::new();
    mac.tool.set("busy");
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    let state = mac.state();
    let lease = std::fs::read_dir(
        std::fs::read_dir(&state)
            .expect("state")
            .next()
            .expect("one")
            .expect("one")
            .path(),
    )
    .expect("a folder")
    .flatten()
    .map(|entry| entry.path())
    .find(|path| path.extension().is_some_and(|e| e == "lease"))
    .expect("a lease");
    drop(open);
    assert!(!finish_when_left(&lease, &mac.tool, Duration::ZERO));
    assert!(mac.is_unlocked());
    mac.tool.unset("busy");
    mac.books("Ledgeline").lock_abandoned();
    assert!(!mac.is_unlocked());
}

#[test]
fn asking_to_lock_says_what_is_in_the_way() {
    let mac = Mac::new();
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");

    let other = mac.app();
    let held = |program: &str, paths: Vec<PathBuf>| {
        Err(LockError::Busy(vec![Holder {
            program: program.into(),
            paths,
            process: None,
        }]))
    };
    assert_eq!(open.lock(), held("Ledgeline Invoicer", Vec::new()));
    other.quit();

    mac.tool.set("busy");
    assert_eq!(
        open.lock(),
        held(
            "Microsoft Excel",
            vec![mac.tool.at.join("inside/march.xlsx")]
        )
    );
    assert!(mac.is_unlocked());
    mac.tool.unset("busy");
    // The tool itself knows one that can't be seen from here.
    mac.tool.set("busy-by-name");
    assert_eq!(open.lock(), held("perl", Vec::new()));
    mac.tool.unset("busy-by-name");
    assert_eq!(open.lock(), Ok(()));
    assert!(!mac.is_unlocked());
    drop(open);
    assert!(eventually(|| mac.is_tidy()));
}

#[test]
fn asking_to_lock_works_on_what_somebody_else_unlocked() {
    let mac = Mac::new();
    mac.tool.unlock_elsewhere(&mac.file);
    let open = mac
        .books("Ledgeline")
        .open(&mac.file, None)
        .expect("joined");
    assert_eq!(open.lock(), Ok(()));
    assert!(!mac.is_unlocked());
}

/// The tool goes on listing the file under the name it had.
#[test]
fn renaming_the_file_while_it_is_open_changes_nothing() {
    let mac = Mac::new();
    let books = mac.books("Ledgeline");
    let first = books
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    let renamed = mac.root().join("Renamed.dmg");
    std::fs::rename(&mac.file, &renamed).expect("renamed");
    let second = books.open(&renamed, None).expect("joined");
    assert_eq!(mac.tool.unlocked().expect("listed").len(), 1);
    drop(first);
    assert!(stays(|| mac.is_unlocked()));
    drop(second);
    assert!(eventually(|| !mac.is_unlocked()));
}

#[test]
fn a_copy_is_a_different_file() {
    let mac = Mac::new();
    let books = mac.books("Ledgeline");
    let copy = mac.root().join("Copy.dmg");
    std::fs::copy(&mac.file, &copy).expect("copied");
    let one = books
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    let other = books.open(&copy, Some(&mac.password())).expect("opened");
    drop(one);
    assert!(eventually(
        || mac.tool.unlocked().expect("listed").len() == 1
    ));
    assert_eq!(mac.tool.unlocked().expect("listed")[0].file, copy);
    drop(other);
    assert!(eventually(|| !mac.is_unlocked()));
}

#[test]
fn a_journal_is_traced_to_the_file_it_is_in() {
    let mac = Mac::new();
    let books = mac.books("Ledgeline");
    let journal = mac.tool.at.join("inside/Books/main.journal");
    assert_eq!(books.file_holding(&journal), Ok(None));
    let _open = books
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    let holding = books.file_holding(&journal).expect("asked").expect("found");
    assert_eq!((&holding.path, holding.needs_password), (&mac.file, true));
    assert_eq!(books.file_holding(&mac.file), Ok(None));
}

#[test]
fn nothing_kept_on_disk_holds_the_password() {
    let mac = Mac::new();
    let _open = mac
        .books("Ledgeline")
        .open(&mac.file, Some(&mac.password()))
        .expect("opened");
    let folder = std::fs::read_dir(mac.state())
        .expect("state")
        .next()
        .expect("one")
        .expect("one")
        .path();
    let kept: Vec<String> = std::fs::read_dir(folder)
        .expect("a folder")
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).expect("text"))
        .collect();
    assert_eq!(kept.len(), 3, "gate, lease and marker: {kept:?}");
    assert!(kept.iter().all(|text| !text.contains(PASSWORD)), "{kept:?}");
}
