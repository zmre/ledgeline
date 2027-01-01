//! Over [`FakeUnlocker`]'s made-up files, with an app that only notes what it is
//! asked to do.

use std::sync::Mutex;

use tempfile::TempDir;

use super::super::testing::{FakeWorld, PASSWORD};
use super::*;

/// An app, its folders, and the made-up files it can open.
struct App {
    protected: ProtectedBooks,
    world: FakeWorld,
    _scratch: TempDir,
    dirs: AppDirs,
    open: Mutex<Option<PathBuf>>,
    saving: Mutex<bool>,
    events: Arc<Mutex<Vec<BooksEvent>>>,
}

impl BooksHost for App {
    fn protected(&self) -> &ProtectedBooks {
        &self.protected
    }

    fn open_books(&self, main: &Path) -> Result<(), String> {
        std::fs::read_to_string(main).map_err(|error| error.to_string())?;
        *lock(&self.open) = Some(main.to_path_buf());
        Ok(())
    }

    fn close_books(&self) -> Result<(), String> {
        if *lock(&self.saving) {
            return Err("still saving".into());
        }
        *lock(&self.open) = None;
        Ok(())
    }

    fn has_books(&self) -> bool {
        lock(&self.open).is_some()
    }
}

impl App {
    fn new() -> Self {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let world = FakeWorld::new(scratch.path());
        let dirs = AppDirs::under(world.root().join("app"));
        let protected = world.protected("Ledgeline", &dirs);
        let events = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&events);
        protected.listen(move |event| lock(&heard).push(event));
        Self {
            protected,
            world,
            _scratch: scratch,
            dirs,
            open: Mutex::default(),
            saving: Mutex::default(),
            events,
        }
    }

    fn file(&self, name: &str, facts: &str, files: &[(&str, &str)]) -> PathBuf {
        self.world.file(name, facts, files)
    }

    fn our_books(&self) -> PathBuf {
        self.world.our_books("2026-01-01 Opening\n")
    }

    fn volumes(&self) -> PathBuf {
        self.world.volumes()
    }

    fn is_open(&self, at: &str) -> bool {
        lock(&self.open).as_deref() == Some(&self.volumes().join(at))
    }

    fn ask(&self, file: &Path) -> Result<Page, String> {
        self.protected.ask_for(self, file)
    }

    fn unlock(&self, password: &str) -> Outcome {
        self.protected
            .unlock(self, Some(Password::new(password.into())))
    }

    fn status(&self) -> Status {
        self.protected.status(self)
    }

    fn state(&self) -> StateName {
        self.status().state
    }

    fn heard(&self) -> Vec<BooksEvent> {
        std::mem::take(&mut lock(&self.events))
    }

    /// Our books, open.
    fn with_books_open() -> (Self, PathBuf) {
        let app = Self::new();
        let file = app.our_books();
        assert_eq!(app.ask(&file), Ok(Page::Unlock));
        assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
        app.heard();
        (app, file)
    }
}

#[test]
fn a_password_opens_the_books() {
    let app = App::new();
    let file = app.our_books();
    assert_eq!(app.ask(&file), Ok(Page::Unlock));
    let asked = app.status();
    assert_eq!(asked.state, StateName::Locked);
    assert_eq!(asked.name, "Our Books");
    assert!(asked.has_password && !asked.can_go_back && !asked.gone && !asked.just_locked);

    assert_eq!(app.unlock("something else"), Outcome::WrongPassword);
    assert_eq!(
        app.protected.unlock(&app, None),
        Outcome::NeedsPassword,
        "it is not taken for a file without one"
    );
    assert_eq!(app.state(), StateName::Locked);

    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    assert!(app.is_open("Books/main.journal"));
    let main = app.volumes().join("Books/main.journal");
    assert_eq!(app.heard(), [BooksEvent::Opened(main.clone())]);
    assert_eq!(app.state(), StateName::Open);
    assert!(app.protected.can_lock());
    assert_eq!(app.protected.recent(&main), file, "not the journal in it");
}

#[test]
fn a_file_without_a_password_just_opens() {
    let app = App::new();
    let file = app.file("Archive", "", &[("Old/2019.journal", "")]);
    assert_eq!(app.ask(&file), Ok(Page::Books));
    assert!(app.is_open("Old/2019.journal"));
    let status = app.status();
    assert_eq!(status.state, StateName::Open);
    assert!(!status.has_password && !app.protected.can_lock());
}

#[test]
fn the_main_journal_is_asked_for_once() {
    let app = App::new();
    let file = app.file(
        "Our Books",
        &format!("password = {PASSWORD}\nid = one"),
        &[("Books/shop.journal", ""), ("Books/home.journal", "")],
    );
    app.ask(&file).expect("asked");
    assert_eq!(app.unlock(PASSWORD), Outcome::ChooseMain);
    let status = app.status();
    assert_eq!(status.state, StateName::ChooseMain);
    assert_eq!(status.candidates, ["home.journal", "shop.journal"]);
    assert!(matches!(
        app.protected.choose_main(&app, 7),
        Outcome::Failed { .. }
    ));
    assert_eq!(app.protected.choose_main(&app, 1), Outcome::Ok);
    assert!(app.is_open("Books/shop.journal"));

    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    assert!(app.is_open("Books/shop.journal"));
    let kept = std::fs::read_to_string(app.dirs.config_file(STORE_FILE).expect("a place"))
        .expect("remembered");
    assert!(!kept.contains(PASSWORD), "{kept}");
}

#[test]
fn the_journal_that_includes_the_others_is_the_main_one() {
    let app = App::new();
    let file = app.file(
        "Our Books",
        "",
        &[
            ("Books/all.journal", "include 2025.journal\n"),
            ("Books/2025.journal", ""),
        ],
    );
    assert_eq!(app.ask(&file), Ok(Page::Books));
    assert!(app.is_open("Books/all.journal"));
}

#[test]
fn what_ledgeline_keeps_beside_the_books_raises_no_question() {
    let app = App::new();
    let file = app.file(
        "Our Books",
        "",
        &[
            ("Books/shop.journal", ""),
            ("Books/recognition.journal", ""),
            ("Books/time.journal", ""),
            ("Books/projection-hiring.journal", ""),
        ],
    );
    assert_eq!(app.ask(&file), Ok(Page::Books));
    assert!(app.is_open("Books/shop.journal"));
}

#[test]
fn several_folders_in_one_file() {
    let app = App::new();
    let one = app.file(
        "Mixed",
        "",
        &[
            ("Photos/cat.txt", ""),
            ("Money/main.journal", "2026-01-01 Opening\n"),
        ],
    );
    assert_eq!(app.ask(&one), Ok(Page::Books), "one has the only journal");
    assert!(app.is_open("Money/main.journal"));

    let both = app.file(
        "Both",
        "",
        &[("Home/main.journal", ""), ("Shop/main.journal", "")],
    );
    assert_eq!(app.ask(&both), Ok(Page::Unlock));
    let status = app.status();
    assert_eq!(
        status.candidates,
        ["Home/main.journal", "Shop/main.journal"]
    );
    assert!(status.can_go_back);
    assert_eq!(app.protected.choose_main(&app, 1), Outcome::Ok);
    assert!(app.is_open("Shop/main.journal"));
}

#[test]
fn an_empty_file_and_one_that_cannot_be_opened_say_so() {
    let app = App::new();
    let empty = app.file("New", "", &[("New/readme.txt", "")]);
    assert_eq!(app.ask(&empty), Ok(Page::Unlock));
    assert_eq!(app.state(), StateName::Empty);
    assert_eq!(
        app.protected.folder_to_show(),
        Some(app.volumes().join("New"))
    );

    let new_kind = app.file("Later", "unsupported = yes", &[]);
    assert_eq!(app.ask(&new_kind), Ok(Page::Unlock));
    assert_eq!(app.state(), StateName::Unsupported);
}

/// Under another name, what kind it is only shows once the password is right.
#[test]
fn a_kind_that_is_found_out_after_the_password_says_so_too() {
    let app = App::new();
    let facts = format!("password = {PASSWORD}\nunsupported = yes");
    let file = app.file("Later", &facts, &[]);
    assert_eq!(app.ask(&file), Ok(Page::Unlock));
    assert_eq!(app.state(), StateName::Locked);
    assert_eq!(app.unlock(PASSWORD), Outcome::Unsupported);
    assert_eq!(app.state(), StateName::Unsupported);
    assert_eq!(app.status().name, "Later");
}

#[test]
fn words_nobody_understands_are_passed_on_with_care() {
    assert_eq!(
        Outcome::from(UnlockError::Unclear("Falsches Kennwort".into())),
        Outcome::Failed {
            message: "These books couldn't be unlocked. The password may be wrong.".into(),
            detail: Some("macOS said: Falsches Kennwort".into()),
        }
    );
}

#[test]
fn an_asif_file_opens_and_is_remembered_like_any_other() {
    let app = App::new();
    let made = app.our_books();
    let file = made.with_extension("asif");
    std::fs::rename(made, &file).expect("renamed");
    assert_eq!(app.ask(&file), Ok(Page::Unlock));
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    let main = app.volumes().join("Books/main.journal");
    assert_eq!(app.protected.recent(&main), file);
    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert_eq!(app.state(), StateName::Locked);
}

#[test]
fn going_back_to_the_books_behind_the_question() {
    let (app, _) = App::with_books_open();
    let other = app.file(
        "Shop",
        "password = another",
        &[("Shop/main.journal", "2026-01-01 Opening\n")],
    );
    assert_eq!(app.ask(&other), Ok(Page::Unlock));
    assert!(app.status().can_go_back);
    assert_eq!(app.protected.cancel(&app), Outcome::Ok);
    assert_eq!(app.state(), StateName::Open);
    assert!(app.is_open("Books/main.journal"));
}

#[test]
fn locking_closes_the_books_first() {
    let (app, _) = App::with_books_open();
    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert!(!app.has_books());
    assert!(!app.volumes().join("Books").exists());
    assert_eq!(app.heard(), [BooksEvent::Closed, BooksEvent::Changed]);
    let status = app.status();
    assert_eq!(status.state, StateName::Locked);
    assert!(status.just_locked && !status.can_go_back);
    assert!(!app.protected.can_lock());
}

#[test]
fn a_save_under_way_is_not_cut_short() {
    let (app, _) = App::with_books_open();
    *lock(&app.saving) = true;
    assert_eq!(app.protected.lock(&app), Outcome::failed("still saving"));
    assert!(app.is_open("Books/main.journal"));
    assert_eq!(app.state(), StateName::Open);
    assert_eq!(app.heard(), []);
}

#[test]
fn books_another_program_has_open_stay_open() {
    let (app, file) = App::with_books_open();
    std::fs::write(
        &file,
        format!("password = {PASSWORD}\nid = one\nbusy = Microsoft Excel|march.xlsx"),
    )
    .expect("changed");
    assert_eq!(
        app.protected.lock(&app),
        Outcome::Busy {
            holders: vec![WireHolder {
                program: "Microsoft Excel".into(),
                files: vec!["march.xlsx".into()],
            }]
        }
    );
    assert!(app.is_open("Books/main.journal"));
    assert_eq!(app.state(), StateName::Open);
}

#[test]
fn books_another_of_our_apps_has_open_are_never_closed() {
    let (app, file) = App::with_books_open();
    let other = app.world.protected("Ledgeline Invoicer", &app.dirs);
    // Handed over by path, as one app opens another.
    let main = app.volumes().join("Books/main.journal");
    other
        .open_journal(&main, |_| Ok::<_, String>(()))
        .expect("open");
    assert_eq!(other.recent(&main), file);
    assert_eq!(
        app.protected.lock(&app),
        Outcome::Busy {
            holders: vec![WireHolder {
                program: "Ledgeline Invoicer".into(),
                files: Vec::new(),
            }]
        }
    );
    assert_eq!(app.heard(), [], "nothing was closed");
    drop(other);
    assert_eq!(app.protected.lock(&app), Outcome::Ok);
}

/// Finder has the file open, or another of our apps does.
#[test]
fn books_that_are_open_elsewhere_are_joined_without_a_question() {
    let app = App::new();
    let file = app.our_books();
    app.world.open_elsewhere(&file);
    assert_eq!(app.ask(&file), Ok(Page::Books));
    assert!(app.is_open("Books/main.journal"));
    assert!(app.protected.can_lock(), "it has a password all the same");
    assert!(app.status().has_password);
    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert_eq!(app.state(), StateName::Locked);
}

/// Which journal is the main one was asked for while the file was locked. It
/// isn't asked again when it is open, nor the other way round.
#[test]
fn a_file_is_known_again_whether_it_is_open_or_not() {
    for first_open in [false, true] {
        let app = App::new();
        let file = app.file(
            "Our Books",
            &format!("password = {PASSWORD}\nid = one"),
            &[("Books/shop.journal", ""), ("Books/home.journal", "")],
        );
        let open = |elsewhere: bool| {
            if elsewhere {
                app.world.open_elsewhere(&file);
                app.ask(&file).map(|_| ()).expect("joined");
            } else {
                assert_eq!(app.ask(&file), Ok(Page::Unlock));
                app.unlock(PASSWORD);
            }
        };
        open(first_open);
        assert_eq!(app.state(), StateName::ChooseMain);
        assert_eq!(app.protected.choose_main(&app, 1), Outcome::Ok);
        assert_eq!(app.protected.lock(&app), Outcome::Ok);
        open(!first_open);
        assert_eq!(app.state(), StateName::Open, "nothing is asked");
        assert!(app.is_open("Books/shop.journal"));
        let kept = std::fs::read_to_string(app.dirs.config_file(STORE_FILE).expect("a place"))
            .expect("remembered");
        assert_eq!(kept.matches("[[books]]").count(), 1, "{kept}");
        assert!(kept.contains("id = \"one\""), "{kept}");
    }
}

/// Another app hands over a journal in books it has open.
#[test]
fn a_journal_in_open_books_has_its_padlock_and_its_id() {
    let app = App::new();
    let file = app.our_books();
    app.world.open_elsewhere(&file);
    let main = app.volumes().join("Books/main.journal");
    app.protected
        .open_journal(&main, |at| app.open_books(at))
        .expect("open");
    assert!(app.protected.can_lock());
    assert_eq!(app.protected.recent(&main), file);
    let kept = std::fs::read_to_string(app.dirs.config_file(STORE_FILE).expect("a place"))
        .expect("remembered");
    assert!(kept.contains("id = \"one\""), "{kept}");
}

/// The id can't always be read then. It is still the same file.
#[test]
fn an_id_that_cannot_be_read_never_replaces_the_one_that_is_known() {
    let app = App::new();
    let journals = [("Books/shop.journal", ""), ("Books/home.journal", "")];
    let known = format!("password = {PASSWORD}\nid = one");
    let file = app.file("Our Books", &known, &journals);
    let kept = || {
        std::fs::read_to_string(app.dirs.config_file(STORE_FILE).expect("a place"))
            .unwrap_or_default()
    };
    // Never seen before: there is nothing to know it by yet.
    std::fs::write(&file, format!("password = {PASSWORD}")).expect("changed");
    app.world.open_elsewhere(&file);
    assert_eq!(app.ask(&file), Ok(Page::Unlock));
    assert_eq!(app.protected.choose_main(&app, 1), Outcome::Ok);
    assert_eq!(kept(), "");
    assert_eq!(app.protected.lock(&app), Outcome::Ok);

    std::fs::write(&file, &known).expect("changed");
    assert_eq!(app.unlock(PASSWORD), Outcome::ChooseMain);
    assert_eq!(app.protected.choose_main(&app, 1), Outcome::Ok);
    let remembered = kept();
    assert!(remembered.contains("id = \"one\""), "{remembered}");
    assert_eq!(app.protected.lock(&app), Outcome::Ok);

    std::fs::write(&file, format!("password = {PASSWORD}")).expect("changed");
    app.world.open_elsewhere(&file);
    assert_eq!(app.ask(&file), Ok(Page::Books), "it isn't asked again");
    assert!(app.is_open("Books/shop.journal"));
    assert_eq!(kept(), remembered);
}

/// The page is up when the file is unlocked in Finder or by another app.
#[test]
fn the_page_hears_that_the_file_was_unlocked_elsewhere() {
    let app = App::new();
    let file = app.our_books();
    assert_eq!(app.ask(&file), Ok(Page::Unlock));
    assert!(!app.status().open_elsewhere);
    app.world.open_elsewhere(&file);
    let status = app.status();
    assert!(status.open_elsewhere && status.state == StateName::Locked);
    assert_eq!(app.protected.unlock(&app, None), Outcome::Ok);
    assert!(app.is_open("Books/main.journal"));
    assert!(app.protected.can_lock());
    assert!(!app.status().open_elsewhere);
}

/// New books are to go in the very file the page asks about. That isn't somebody
/// else who has it open, not even while it is about to be locked again.
#[test]
fn a_file_unlocked_for_new_books_still_asks_for_its_password() {
    let app = App::new();
    let file = app.our_books();
    assert_eq!(app.ask(&file), Ok(Page::Unlock));
    let Err(NoPlace::StillLocked(asked)) = app.protected.place_for_new(&file) else {
        panic!("it is locked");
    };
    let password = Password::new(PASSWORD.into());
    let place = app
        .protected
        .unlock_for_new(&asked, Some(&password))
        .expect("unlocked");
    assert!(!app.status().open_elsewhere, "only for the new books");

    let dirs = AppDirs::under(app.world.root().join("another app"));
    let other = app.world.protected("Ledgeline Reporter", &dirs);
    let theirs = other.place_for_new(&file).expect("joined");
    assert!(app.status().open_elsewhere, "another app has it too");
    drop(theirs);
    assert!(!app.status().open_elsewhere);

    drop(place);
    assert!(app.volumes().join("Books").exists(), "not locked yet");
    assert!(!app.status().open_elsewhere, "it is about to be");
    app.world.lock_what_nobody_uses();
    assert!(!app.volumes().join("Books").exists());
    app.world.open_elsewhere(&file);
    assert!(app.status().open_elsewhere, "now it is somebody else");
}

/// A sync tool is copying it, say.
#[test]
fn a_file_another_program_is_using_can_be_tried_again() {
    let app = App::new();
    let facts = format!("password = {PASSWORD}\nid = one");
    let file = app.file("Our Books", &facts, &[("Books/main.journal", "")]);
    let set = |more: &str| std::fs::write(&file, format!("{facts}\n{more}")).expect("changed");
    set("in-use = yes");
    assert_eq!(app.ask(&file), Ok(Page::Unlock));
    assert_eq!(app.state(), StateName::InUse);
    assert_eq!(app.status().name, "Our Books");
    assert_eq!(app.protected.unlock(&app, None), Outcome::InUse);
    assert_eq!(app.state(), StateName::InUse);

    set("");
    assert_eq!(app.protected.unlock(&app, None), Outcome::NeedsPassword);
    assert_eq!(app.state(), StateName::Locked);
    // Again, with the password already typed: the page that has it stays.
    set("in-use = yes");
    assert_eq!(app.unlock(PASSWORD), Outcome::InUse);
    assert_eq!(app.state(), StateName::Locked);
    set("");
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
}

/// Whoever has it open lets go a moment later, or turns out to be unlocking it.
#[test]
fn a_file_in_use_for_a_moment_is_waited_for() {
    let app = App::new();
    let file = app.our_books();
    let facts = std::fs::read_to_string(&file).expect("its facts");
    std::fs::write(&file, format!("{facts}\nin-use = yes")).expect("changed");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            app.world.open_elsewhere(&file);
        });
        assert_eq!(app.ask(&file), Ok(Page::Books), "it was joined");
    });
}

/// What a program said is never the main thing, on the page or in a dialog.
#[test]
fn the_words_of_a_program_come_last() {
    let outcome = Outcome::from(UnlockError::Failed("attach failed - no space".into()));
    let json = serde_json::to_value(&outcome).expect("json");
    assert_eq!(json["message"], "These books couldn't be unlocked.");
    assert_eq!(json["detail"], "Details: attach failed - no space");
    let app = App::new();
    let gone = app.world.root().join("gone.dmg");
    assert_eq!(
        app.ask(&gone),
        Err("This file isn't there any more.".into())
    );
}

#[test]
fn a_folder_that_goes_away_is_noticed_and_nothing_is_dropped() {
    let (app, _) = App::with_books_open();
    // Pulled out: the file is as it was, and nothing is unlocked.
    let inside = app.world.root().join(".locked/Our Books/Books");
    std::fs::rename(app.volumes().join("Books"), inside).expect("moved");
    std::fs::remove_file(app.world.root().join(".unlocked/Our Books")).expect("removed");
    let status = app.status();
    assert_eq!(status.state, StateName::Locked);
    assert!(status.gone && !status.can_go_back);
    assert!(app.has_books(), "a page may have something typed on it");
    assert_eq!(app.heard(), [BooksEvent::Changed]);
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    assert_eq!(app.state(), StateName::Open);
}

#[test]
fn a_drive_that_was_away_is_tried_again() {
    let app = App::new();
    let journal = app.world.root().join("stick/main.journal");
    app.protected.ask_for_away(journal.clone());
    assert_eq!(app.state(), StateName::Away);
    assert_eq!(app.protected.unlock(&app, None), Outcome::Missing);
    std::fs::create_dir(app.world.root().join("stick")).expect("plugged in");
    std::fs::write(&journal, "").expect("there");
    assert_eq!(app.protected.unlock(&app, None), Outcome::Ok);
    assert_eq!(app.heard(), [BooksEvent::Opened(journal)]);
    assert_eq!(app.state(), StateName::None);
}

#[test]
fn opening_ordinary_books_lets_go_of_the_protected_ones() {
    let (app, _) = App::with_books_open();
    let plain = app.world.root().join("plain.journal");
    std::fs::write(&plain, "").expect("a file");
    let refused = app
        .protected
        .open_journal(&plain, |_| Err::<(), _>("no".to_string()));
    assert_eq!(refused, Err(OpenJournalError::Journal("no".into())));
    assert_eq!(app.state(), StateName::Open, "nothing changed");
    app.protected
        .open_journal(&plain, |at| app.open_books(at))
        .expect("open");
    assert_eq!(app.state(), StateName::None);
    assert!(!app.protected.can_lock());
    assert_eq!(app.protected.recent(&plain), plain);
}

#[test]
fn read_only_and_nearly_full_books_say_so() {
    let app = App::new();
    let archive = app.file(
        "Archive",
        "read-only = yes\nleft = 0",
        &[("Old/a.journal", "")],
    );
    app.ask(&archive).expect("open");
    let status = app.status();
    assert!(status.read_only);
    assert_eq!(status.left, None, "nothing can be saved anyway");

    let full = app.file("Full", "left = 8000000", &[("Full/a.journal", "12345")]);
    app.ask(&full).expect("open");
    assert_eq!(app.status().left, Some(8_000_000));
    let main = app.volumes().join("Full/a.journal");
    assert_eq!(app.protected.check_room(7_999_995, &main), Ok(()));
    let error = app
        .protected
        .check_room(7_999_996, &main)
        .expect_err("too much");
    assert!(error.starts_with("There isn't enough room left"), "{error}");
}

#[test]
fn a_start_goes_to_the_last_books_or_the_named_ones() {
    let app = App::new();
    let start = |asked: Option<&Path>| Launch::new(asked.map(Path::to_path_buf), &app.dirs);
    assert_eq!(start(None), Launch::Nothing);
    let file = app.our_books();
    assert_eq!(start(Some(&file)), Launch::Protected(file.clone()));
    let journal = app.world.root().join("a.journal");
    std::fs::write(&journal, "").expect("a file");
    assert_eq!(start(Some(&journal)), Launch::Journal(journal.clone()));
    crate::recents::record(&app.dirs, &file);
    assert_eq!(start(None), Launch::Protected(file));
}

#[test]
fn where_there_is_no_tool_ordinary_books_still_open() {
    let app = App::new();
    let none = ProtectedBooks::unavailable();
    let file = app.our_books();
    assert!(none.ask_for(&app, &file).is_err());
    assert_eq!(none.open_journal(&file, |_| Ok::<_, String>(3)), Ok(3));
    assert!(!none.can_lock());
}

impl App {
    fn book_dirs(&self) -> BookDirs {
        self.protected.book_dirs(&self.dirs)
    }

    /// How many times the app is told to put away what it has open.
    fn count_leaving(&self) -> impl Fn() -> usize + use<> {
        let left = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&left);
        self.protected.on_leaving(move || *lock(&counted) += 1);
        move || *lock(&left)
    }

    fn open_plain(&self) -> PathBuf {
        let plain = self.world.root().join("plain.journal");
        std::fs::write(&plain, "").expect("a file");
        self.protected
            .open_journal(&plain, |at| self.open_books(at))
            .expect("open");
        plain
    }
}

#[test]
fn what_an_app_keeps_goes_into_protected_books_and_nowhere_else_once_they_are_locked() {
    let app = App::new();
    let ordinary = BookDirs::of_app(&app.dirs);
    assert_eq!(app.book_dirs(), ordinary);
    let left = app.count_leaving();

    let file = app.our_books();
    app.ask(&file).expect("asked");
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    let books = app.volumes().join("Books");
    let inside = app.book_dirs();
    let cache = inside.cache_dir.clone().expect("a cache folder");
    assert!(cache.starts_with(&books) && inside.temp_dir.starts_with(&books));
    let told = left();

    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert_eq!(left(), told + 1, "nothing of ours may keep them busy");
    let locked = app.book_dirs();
    assert_eq!((&locked.state_dir, &locked.cache_dir), (&None, &None));
    assert!(!books.exists(), "and none was made where they were");

    app.open_plain();
    assert_eq!(app.book_dirs(), ordinary);
}

/// The app writes as soon as it has the books, which is before they count as
/// open here.
#[test]
fn the_folders_are_right_from_the_first_moment() {
    let app = App::new();
    let journal = app.volumes().join("Books/main.journal");
    app.our_books();
    let tool = super::super::FakeUnlocker::new(app.world.root());
    let password = Password::new(PASSWORD.into());
    super::super::Unlocker::unlock(
        &tool,
        &app.world.root().join("Our Books.dmg"),
        Some(&password),
    )
    .expect("unlocked, as in Finder");

    let refused = app.protected.open_journal(&journal, |_| {
        assert!(app.book_dirs().temp_dir.starts_with(app.volumes()));
        Err::<(), _>("no")
    });
    assert_eq!(refused, Err(OpenJournalError::Journal("no")));
    assert_eq!(app.book_dirs(), BookDirs::of_app(&app.dirs));
}

#[test]
fn leaving_protected_books_for_others_puts_everything_away_before_they_are_locked() {
    let (app, _) = App::with_books_open();
    let books = app.volumes().join("Books");
    let seen = Arc::new(Mutex::new(None));
    let noted = Arc::clone(&seen);
    let folder = books.clone();
    app.protected
        .on_leaving(move || *lock(&noted) = Some(folder.exists()));
    app.open_plain();
    assert_eq!(*lock(&seen), Some(true));
}

#[test]
fn what_a_crashed_app_left_in_the_books_is_removed_when_they_open() {
    let app = App::new();
    let left = "Books/.ledgeline-private/tmp/ledgeline-stage-1/data.csv";
    let kept = "Books/.ledgeline-private/state/ai-changesets/1.json";
    let file = app.file(
        "Our Books",
        &format!("password = {PASSWORD}\nid = one"),
        &[("Books/main.journal", ""), (left, "x"), (kept, "x")],
    );
    app.ask(&file).expect("asked");
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    assert!(!app.volumes().join(left).exists());
    assert!(app.volumes().join(kept).exists());
}

#[tokio::test]
async fn long_work_stops_when_the_books_are_locked() {
    let (app, _) = App::with_books_open();
    assert_eq!(app.protected.unless_left(async { 1 }).await, Some(1));
    let work = app.protected.unless_left(std::future::pending::<()>());
    let locking = async {
        assert_eq!(app.protected.lock(&app), Outcome::Ok);
    };
    assert_eq!(tokio::join!(work, locking).0, None);
}

/// Unlocked in Finder, joined, and then given another name.
#[cfg(unix)]
#[test]
fn a_file_renamed_while_it_is_open_is_locked_all_the_same() {
    let app = App::new();
    let file = app.our_books();
    app.world.open_elsewhere(&file);
    assert_eq!(app.ask(&file), Ok(Page::Books));
    std::fs::rename(&file, file.with_file_name("Renamed.dmg")).expect("renamed");
    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert!(!app.volumes().join("Books").exists(), "they can't be read");
}

/// The tool no longer lists them, for whatever reason.
#[test]
fn books_that_can_still_be_read_are_never_called_locked() {
    let (app, _) = App::with_books_open();
    std::fs::remove_file(app.world.root().join(".unlocked/Our Books")).expect("forgotten");
    let Outcome::Failed { message, .. } = app.protected.lock(&app) else {
        panic!("they aren't locked")
    };
    assert!(message.contains("Eject its disk in Finder"), "{message}");
    assert_eq!(app.state(), StateName::Open);
    assert!(app.is_open("Books/main.journal"));
}

/// A program that was started here, and has `march.xlsx` open in the books.
#[cfg(unix)]
fn program_in_the_way(file: &Path, name: &str) -> std::process::Child {
    let program = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("it starts");
    let facts = std::fs::read_to_string(file).expect("its facts");
    let busy = format!("{facts}\nbusy = {name}|march.xlsx|{}", program.id());
    std::fs::write(file, busy).expect("changed");
    program
}

/// It is a child of the app, and may hold text nobody has saved.
#[cfg(unix)]
#[test]
fn an_editor_opened_from_the_app_is_named_and_never_stopped() {
    let (app, file) = App::with_books_open();
    let mut editor = program_in_the_way(&file, "Typora");
    let locked = app.protected.lock(&app);
    let running = editor.try_wait().expect("asked").is_none();
    editor.kill().expect("stopped");
    editor.wait().expect("ended");
    assert_eq!(
        locked,
        Outcome::Busy {
            holders: vec![WireHolder {
                program: "Typora".into(),
                files: vec!["march.xlsx".into()],
            }]
        }
    );
    assert!(running);
    assert!(app.is_open("Books/main.journal"));
}

#[cfg(unix)]
#[test]
fn a_tool_of_ours_is_stopped_when_it_takes_too_long() {
    let (app, file) = App::with_books_open();
    let facts = std::fs::read_to_string(&file).expect("its facts");
    let mut hledger = program_in_the_way(&file, "hledger");
    let ours = ledgeline_core::own_programs::Running::new(hledger.id());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            hledger.wait().expect("ended");
            drop(ours);
            std::fs::write(&file, facts).expect("changed");
        });
        assert_eq!(app.protected.lock(&app), Outcome::Ok);
    });
}

/// Letting go drops statements waiting to be imported.
#[test]
fn nothing_is_put_away_while_another_program_keeps_the_books_open() {
    let (app, file) = App::with_books_open();
    let left = app.count_leaving();
    let facts = std::fs::read_to_string(&file).expect("its facts");
    std::fs::write(&file, format!("{facts}\nbusy = Numbers|march.xlsx")).expect("changed");
    assert!(matches!(app.protected.lock(&app), Outcome::Busy { .. }));
    assert_eq!(left(), 0);
    std::fs::write(&file, facts).expect("changed");
    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert_eq!(left(), 1);
}

/// They would open as ordinary books, and what is kept about them would not be
/// protected.
#[test]
fn books_that_cannot_be_kept_track_of_are_not_opened_as_ordinary_ones() {
    let app = App::new();
    let file = app.our_books();
    app.world.open_elsewhere(&file);
    let main = app.volumes().join("Books/main.journal");
    let refused = || {
        let opened = app
            .protected
            .open_journal(&main, |_| -> Result<(), String> { panic!("it was opened") });
        opened.expect_err("refused").to_string()
    };
    // Nowhere to note who has them open.
    std::fs::write(app.world.root().join("state"), "").expect("in the way");
    assert!(refused().contains("the protected file Our Books"));
    std::fs::remove_file(app.world.root().join("state")).expect("out of the way");
    // Nor any way to ask.
    let broken = app.world.root().join(".broken");
    std::fs::write(&broken, "").expect("broken");
    let message = refused();
    assert!(message.contains("couldn't be checked"), "{message}");
    assert!(message.contains("the made-up tool is broken"), "{message}");

    // At a start the app has them open by then.
    app.open_books(&main).expect("open");
    let start = app.protected.begin(&app, &Launch::Journal(main.clone()));
    assert_eq!(start, Err(message));
    assert!(!app.has_books());
    std::fs::remove_file(&broken).expect("mended");
    app.open_books(&main).expect("open");
    assert_eq!(
        app.protected.begin(&app, &Launch::Journal(main)),
        Ok(Page::Books)
    );
    assert!(app.has_books() && app.protected.can_lock());
}

/// There is nothing to protect, so they open as they would without any of this.
#[test]
fn books_with_no_password_open_even_when_they_cannot_be_kept_track_of() {
    let app = App::new();
    let file = app.file("Plain", "", &[("Plain/main.journal", "")]);
    app.world.open_elsewhere(&file);
    // Nowhere to note who has them open.
    std::fs::write(app.world.root().join("state"), "").expect("in the way");
    let main = app.volumes().join("Plain/main.journal");
    let opened = app.protected.open_journal(&main, |at| app.open_books(at));
    assert_eq!(opened, Ok(()));
    assert!(app.is_open("Plain/main.journal"));
    assert_eq!(app.state(), StateName::None);
    assert_eq!(app.book_dirs(), BookDirs::of_app(&app.dirs));
}

/// `lsof` lists it, and then it ends before anybody looks at the list.
#[cfg(unix)]
#[test]
fn a_tool_that_has_just_finished_is_not_in_the_way() {
    let (app, file) = App::with_books_open();
    let facts = std::fs::read_to_string(&file).expect("its facts");
    let mut hledger = program_in_the_way(&file, "hledger");
    hledger.kill().expect("stopped");
    hledger.wait().expect("ended");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::fs::write(&file, facts).expect("changed");
        });
        assert_eq!(app.protected.lock(&app), Outcome::Ok);
    });
    // Nor is it named when they stay open for a reason nobody knows.
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    let mut hledger = program_in_the_way(&file, "hledger");
    hledger.kill().expect("stopped");
    hledger.wait().expect("ended");
    let holders = Vec::new();
    assert_eq!(app.protected.lock(&app), Outcome::Busy { holders });
}

#[test]
fn what_is_remembered_of_the_books_goes_only_once_they_are_left() {
    let (app, _) = App::with_books_open();
    let forgot = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&forgot);
    app.protected.on_left(move || *lock(&counted) += 1);
    let left = app.count_leaving();

    let broken = app.world.root().join(".broken");
    std::fs::write(&broken, "").expect("broken");
    assert!(matches!(app.protected.lock(&app), Outcome::Failed { .. }));
    assert_eq!((left(), *lock(&forgot)), (1, 0));
    std::fs::remove_file(&broken).expect("mended");

    assert_eq!(app.protected.lock(&app), Outcome::Ok);
    assert_eq!(*lock(&forgot), 1);
    assert_eq!(app.unlock(PASSWORD), Outcome::Ok);
    let before = *lock(&forgot);
    app.open_plain();
    assert_eq!(*lock(&forgot), before + 1);
}

/// The disk is let go of a moment after the tool that had it open has ended.
#[cfg(unix)]
#[test]
fn a_tool_of_ours_that_ran_for_a_while_is_given_a_moment_too() {
    let (app, file) = App::with_books_open();
    let facts = std::fs::read_to_string(&file).expect("its facts");
    let mut hledger = program_in_the_way(&file, "hledger");
    let ours = ledgeline_core::own_programs::Running::new(hledger.id());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(NOBODY_KNOWN * 2);
            hledger.kill().expect("stopped");
            hledger.wait().expect("ended");
            drop(ours);
            std::thread::sleep(NOBODY_KNOWN / 2);
            std::fs::write(&file, facts).expect("changed");
        });
        assert_eq!(app.protected.lock(&app), Outcome::Ok);
    });
}
