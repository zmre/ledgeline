//! [`TimerCore`] driven as Ledgeline Timer drives it, over a private copy of
//! `invoicer/fixtures/time` (clock: 2026-11-26) and a temporary config and
//! data folder (`AppDirs::under`): never the machine's own `ui-prefs.toml`.
//! The Invoicer's side is played by `invoicer_core` itself, opened apart, as
//! another process would.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use invoicer_core::time::tracking::Target;
use invoicer_core::time::{TimeBooks, TimePrefs, parse_moment};
use ledgeline_core::vault::VaultPath;

use super::*;

const CONFIG_PREFS: &str = "[time]\nperson = \"pat\"\n";

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    /// The settings' `books`: the main journal, absolute.
    main: String,
    dirs: AppDirs,
    clock: Arc<Mutex<NaiveDateTime>>,
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("mkdir");
    for entry in std::fs::read_dir(from).expect("read_dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

fn at(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S").expect("time")
}

/// The fixture, pat tracking (`[time] person`), no books chosen yet.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/time"),
        &root,
    );
    let dirs = AppDirs::under(dir.path().join("app"));
    let config = dirs.config_dir.clone().expect("config");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(config.join(ui_prefs::GLOBAL_FILE), CONFIG_PREFS).expect("prefs");
    let main = root.join("books.journal").to_string_lossy().into_owned();
    Fixture {
        dir,
        root,
        main,
        dirs,
        clock: Arc::new(Mutex::new(at("2026-11-26T14:00:00"))),
    }
}

impl Fixture {
    /// A Timer over the fixture's folders, on its clock.
    fn core(&self) -> Arc<TimerCore> {
        let clock = Arc::clone(&self.clock);
        TimerCore::with_clock(self.dirs.clone(), Arc::new(move || *lock(&clock)))
    }

    /// A Timer with the fixture's books chosen.
    fn opened(&self) -> Arc<TimerCore> {
        let core = self.core();
        core.save_settings(TimerSettings {
            books: Some(self.main.clone()),
            ..core.settings()
        })
        .expect("books chosen");
        core
    }

    fn set_clock(&self, text: &str) {
        *lock(&self.clock) = at(text);
    }

    fn global_prefs(&self) -> String {
        std::fs::read_to_string(self.dirs.config_file(ui_prefs::GLOBAL_FILE).expect("file"))
            .expect("reads")
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.root.join(relative)).expect("reads")
    }

    /// The tracker preferences as the Invoicer reads them for these books.
    fn invoicer_prefs(&self) -> TimePrefs {
        invoicer_prefs_of(&self.main, &self.dirs)
    }

    /// The Invoicer (another process) toggling `account` for pat at `when`.
    fn invoicer_toggles(&self, account: &str, when: &str) {
        invoicer_toggle(&self.main, &self.dirs, account, when);
    }

    /// The Invoicer's toggle, made by the Timer's next write after it has
    /// read its settings and before it takes the tracker's lock.
    fn meanwhile_invoicer_toggles(&self, core: &TimerCore, account: &str, when: &str) {
        let (main, dirs) = (self.main.clone(), self.dirs.clone());
        let (account, when) = (account.to_string(), when.to_string());
        *lock(&core.shared.meanwhile) = Some(Box::new(move || {
            invoicer_toggle(&main, &dirs, &account, &when);
        }));
    }
}

/// The books whose main journal is `main` as the Invoicer opens them, apart
/// from the Timer.
fn invoicer_books(main: &str) -> (TimeBooks, Arc<dyn Vault>, VaultPath) {
    let (vault, main) = LocalVault::for_journal(Path::new(main)).expect("vault");
    let vault: Arc<dyn Vault> = Arc::new(vault);
    let time = TimeBooks::open(Arc::clone(&vault), main.clone()).expect("time");
    (time, vault, main)
}

/// The tracker preferences as the Invoicer reads them for the books `main`,
/// from `dirs`.
fn invoicer_prefs_of(main: &str, dirs: &AppDirs) -> TimePrefs {
    let (_, vault, main) = invoicer_books(main);
    let session = UiPrefsSession::default();
    let ctx = invoicer_prefs::books_context(
        &session,
        dirs.config_file(ui_prefs::GLOBAL_FILE),
        &vault,
        &main,
    );
    TimePrefs::from_prefs(ui_prefs::current(&ctx).prefs())
}

/// The Invoicer (another process) toggling `account` for pat at `when` in
/// the books `main`, over `dirs`.
fn invoicer_toggle(main: &str, dirs: &AppDirs, account: &str, when: &str) {
    let (time, _, _) = invoicer_books(main);
    let stops = LastStops::in_dir(dirs.data_dir.as_deref());
    let prefs = invoicer_prefs_of(main, dirs);
    Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    }
    .toggle(
        &Target::Account(account.to_string()),
        &parse_moment(when).expect("moment"),
    )
    .expect("the Invoicer's toggle");
}

#[test]
fn settings_round_trip_through_the_global_file_only() {
    let fixture = fixture();
    let ledger_file = fixture.read("ledgeline.toml");
    let core = fixture.core();
    assert_eq!(
        core.settings(),
        TimerSettings {
            books: None,
            hotkey: "ctrl+alt+cmd+t".to_string(),
            direct_keys: false,
            toast: true,
            running_shows: RunningShows::Account,
        }
    );
    let state = core.state();
    assert_eq!(state.books, None);
    assert_eq!(state.problem.as_deref(), Some("No books chosen"));
    assert_eq!(core.toggle_slot(1), Err(TimerError::NoBooks));
    let chosen = TimerSettings {
        books: Some(fixture.main.clone()),
        hotkey: "ctrl+shift+space".to_string(),
        direct_keys: true,
        toast: false,
        running_shows: RunningShows::Session,
    };
    core.save_settings(chosen.clone()).expect("saves");
    assert_eq!(core.settings(), chosen);
    // Another Timer (a relaunch) reads the same.
    assert_eq!(fixture.core().settings(), chosen);
    let text = fixture.global_prefs();
    assert!(text.contains("[timer]"), "{text}");
    assert!(text.contains("hotkey = \"ctrl+shift+space\""), "{text}");
    assert!(text.contains("running-shows = \"session\""), "{text}");
    assert!(text.contains("person = \"pat\""), "{text}");
    // Never the books' ledgeline.toml.
    assert_eq!(fixture.read("ledgeline.toml"), ledger_file);
    let state = core.state();
    assert_eq!(state.books.as_deref(), Some(fixture.main.as_str()));
    assert_eq!(state.books_name.as_deref(), Some("books"));
    assert!(state.configured);
    assert_eq!(state.problem, None);
    assert_eq!(state.person.as_deref(), Some("pat"));
    assert_eq!(state.step, 5);
    // A relative path is refused; no books is allowed (and an empty hotkey
    // reads back as the default).
    assert!(matches!(
        core.save_settings(TimerSettings {
            books: Some("books.journal".to_string()),
            ..chosen.clone()
        }),
        Err(TimerError::Books { .. })
    ));
    core.save_settings(TimerSettings {
        books: None,
        hotkey: String::new(),
        ..chosen
    })
    .expect("saves");
    assert_eq!(core.settings().books, None);
    assert_eq!(core.settings().hotkey, "ctrl+alt+cmd+t");
}

#[test]
fn books_that_cant_be_used_say_why() {
    let fixture = fixture();
    let core = fixture.core();
    let missing = fixture
        .root
        .join("gone.journal")
        .to_string_lossy()
        .into_owned();
    core.save_settings(TimerSettings {
        books: Some(missing.clone()),
        ..core.settings()
    })
    .expect("saves");
    let state = core.state();
    assert_eq!(state.books.as_deref(), Some(missing.as_str()));
    assert!(
        state
            .problem
            .as_deref()
            .is_some_and(|problem| problem.contains("isn't there")),
        "{state:?}"
    );
    // Asked again in a while: the books may be on a volume not mounted yet.
    assert_eq!(state.refresh_in_seconds, Some(30.0));
    assert_eq!(state.today_text, "0m");
    assert!(matches!(core.stop(), Err(TimerError::Books { .. })));
    // Books with no time roll-up: usable, not set up.
    let plain = fixture.dir.path().join("plain");
    std::fs::create_dir_all(&plain).expect("mkdir");
    std::fs::write(plain.join("main.journal"), "; Plain Books\n").expect("write");
    core.save_settings(TimerSettings {
        books: Some(plain.join("main.journal").to_string_lossy().into_owned()),
        ..core.settings()
    })
    .expect("saves");
    let state = core.state();
    assert_eq!(state.problem, None);
    assert!(!state.configured);
    assert_eq!(state.books_name.as_deref(), Some("Plain Books"));
    assert_eq!(core.toggle_slot(1), Err(TimerError::NotSetUp));
    assert!(core.accounts(String::new()).is_empty());
}

#[test]
fn toggle_switch_stop_and_their_toasts() {
    let fixture = fixture();
    let core = fixture.opened();
    core.set_pin(1, Some("clients:acme:advisory".to_string()))
        .expect("pin 1");
    core.set_pin(2, Some("clients:globex:audit".to_string()))
        .expect("pin 2");
    let state = core.state();
    assert_eq!(
        state.slots.iter().map(|slot| slot.key).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 0]
    );
    assert_eq!(state.slots[0].kind, TimerSlotKind::Pinned);
    assert_eq!(
        state.slots[0].label.as_deref(),
        Some("Acme Corp · advisory")
    );
    assert_eq!(state.slots[0].today_minutes, 60);
    assert_eq!(state.slots[0].today_text, "1h 00m");
    assert_eq!(state.today_minutes, 75);
    assert_eq!(state.today_text, "1h 15m");
    // Nothing runs: no title, and nothing to wait for but the files.
    assert_eq!(state.title, None);
    assert_eq!(state.refresh_in_seconds, None);

    let started = core.toggle_slot(1).expect("start");
    assert_eq!(started.change.kind, TimerChangeKind::Started);
    assert_eq!(started.change.text, "▶ Started Acme Corp · advisory (1)");
    assert_eq!(started.change.slot, Some(1));
    // The write answers the state after it, as a refresh would.
    assert_eq!(started.state, core.state());
    // The account's time today: 1h banked, the stretch's reached minutes on
    // top.
    assert_eq!(started.state.title.as_deref(), Some("1h 00m"));
    assert_eq!(started.state.refresh_in_seconds, Some(60.0));
    fixture.set_clock("2026-11-26T14:12:30");
    let state = core.state();
    assert_eq!(state.title.as_deref(), Some("1h 12m"));
    assert_eq!(state.refresh_in_seconds, Some(30.0));
    let running = state.running.clone().expect("running");
    assert_eq!(running.since, "14:00");
    assert_eq!(running.slot, Some(1));
    assert_eq!(running.session_minutes, 12);
    assert_eq!(running.shown_minutes, 72);
    assert_eq!(running.shown_text, "1h 12m");
    assert_eq!(state.slots[0].today_minutes, 72);
    assert_eq!(state.slots[0].today_text, "1h 12m");
    assert!(state.slots[0].running);
    assert_eq!(state.today_minutes, 87);
    assert_eq!(state.today_text, "1h 27m");
    // The figure follows running-shows.
    for (shows, title) in [
        (RunningShows::Session, "12m"),
        (RunningShows::Day, "1h 27m"),
        (RunningShows::Account, "1h 12m"),
    ] {
        core.save_settings(TimerSettings {
            running_shows: shows,
            ..core.settings()
        })
        .expect("saves");
        let state = core.state();
        assert_eq!(state.title.as_deref(), Some(title), "{shows:?}");
        assert_eq!(
            state.running.map(|running| running.shown_text).as_deref(),
            Some(title)
        );
    }

    // Another slot switches: 12m30s banked as 13m.
    let switched = core.toggle_slot(2).expect("switch").change;
    assert_eq!(switched.kind, TimerChangeKind::Switched);
    assert_eq!(switched.started.as_deref(), Some("Globex · audit"));
    assert_eq!(switched.stopped.as_deref(), Some("Acme Corp · advisory"));
    assert_eq!(switched.stopped_minutes, Some(73));
    assert_eq!(
        switched.text,
        "⇄ Globex · audit (Acme Corp · advisory 1h 13m)"
    );
    assert_eq!(switched.slot, Some(2));
    fixture.set_clock("2026-11-26T14:20:00");
    // The running slot toggles off.
    let stopped = core.toggle_slot(2).expect("stop");
    assert_eq!(stopped.change.kind, TimerChangeKind::Stopped);
    assert_eq!(stopped.change.text, "■ Stopped Globex · audit · 8m");
    assert_eq!(stopped.change.stopped_minutes, Some(8));
    assert_eq!(stopped.state.running, None);
    assert_eq!(stopped.state.title, None);
    assert_eq!(stopped.state.refresh_in_seconds, None);
    assert!(!fixture.read("time/pat/2026-11.timedot").contains("running"));
    // Nothing runs: stop, +/− and snap do nothing.
    for outcome in [core.stop(), core.adjust(5), core.snap()] {
        let outcome = outcome.expect("nothing");
        assert_eq!(outcome.change.kind, TimerChangeKind::Nothing);
        assert_eq!(outcome.state, core.state());
    }
    assert_eq!(core.stop().expect("nothing").change.text, "No active timer");
    let refused = core.set_note("clients:globex:audit".to_string(), "x".to_string());
    assert_eq!(
        refused,
        Err(TimerError::Write {
            message: "Globex · audit is no longer running".to_string()
        })
    );
    assert_eq!(core.toggle_slot(0), Err(TimerError::SlotEmpty { slot: 0 }));
}

#[test]
fn every_refusal_says_why_in_its_own_words() {
    // What the Timer shows: each case's `Display`, carried over the FFI as
    // the case's `message` (a flat error).
    for (error, text) in [
        (TimerError::NoBooks, "No books chosen"),
        (
            TimerError::NotSetUp,
            "Time tracking isn't set up in these books",
        ),
        (TimerError::SlotEmpty { slot: 3 }, "Slot 3 is empty"),
        (
            TimerError::Books {
                message: "The books file /x isn't there".to_string(),
            },
            "The books file /x isn't there",
        ),
        (
            TimerError::Write {
                message: "Pins are slots 1–5".to_string(),
            },
            "Pins are slots 1–5",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn other_adjust_snap_and_note() {
    let fixture = fixture();
    let core = fixture.opened();
    core.toggle_slot(1).expect("start");
    fixture.set_clock("2026-11-26T14:20:00");
    core.stop().expect("stop");
    // Other…: an account in no slot starts and is slot 0's, for the
    // Invoicer too. Running with no time yet, it is the first recent as
    // well (slot 1, an empty pin here), and the toast names that key.
    fixture.set_clock("2026-11-26T14:30:00");
    let other = core
        .toggle_account("clients:initech:roadmap".to_string())
        .expect("other");
    assert_eq!(other.change.kind, TimerChangeKind::Started);
    assert_eq!(other.change.slot, Some(1));
    assert!(other.change.text.ends_with(" (1)"), "{}", other.change.text);
    // The state after shows it in slot 0 at once.
    assert_eq!(
        other.state.slots[9].account.as_deref(),
        Some("clients:initech:roadmap")
    );
    assert_eq!(
        fixture.invoicer_prefs().other.as_deref(),
        Some("clients:initech:roadmap")
    );
    assert_eq!(
        fixture.core().state().slots[9].account.as_deref(),
        Some("clients:initech:roadmap")
    );
    // +/− move the running timer's start.
    let more = core.adjust(5).expect("adjust");
    assert_eq!(more.change.kind, TimerChangeKind::Adjusted);
    assert!(more.change.text.ends_with(" +5m"), "{}", more.change.text);
    assert_eq!(more.state.running.expect("running").since, "14:25");
    let less = core.adjust(-5).expect("adjust");
    assert!(less.change.text.ends_with(" −5m"), "{}", less.change.text);
    // Under a minute old, there is nothing to take off.
    fixture.set_clock("2026-11-26T14:30:20");
    let none = core.adjust(-5).expect("adjust");
    assert_eq!(none.change.kind, TimerChangeKind::Adjusted);
    assert!(
        none.change.text.ends_with(" started just now"),
        "{}",
        none.change.text
    );
    // Snap goes back to where the last stop ended.
    let snapped = core.snap().expect("snap");
    assert_eq!(snapped.change.kind, TimerChangeKind::Snapped);
    assert!(
        snapped.change.text.ends_with(" since 14:20"),
        "{}",
        snapped.change.text
    );
    assert_eq!(snapped.state.running.expect("running").since, "14:20");
    let noted = core
        .set_note(
            "clients:initech:roadmap".to_string(),
            "kickoff call".to_string(),
        )
        .expect("note");
    assert_eq!(
        noted.running.expect("running").note.as_deref(),
        Some("kickoff call")
    );
    let refused = core.set_note(
        "clients:initech:roadmap".to_string(),
        "re: kickoff".to_string(),
    );
    // Why, in its first sentence (a one-line toast shows that much).
    assert!(
        matches!(&refused, Err(TimerError::Write { message })
            if message.starts_with("`re:` would be read as a tag, so the note would change meaning. ")
                && message.ends_with("(for example: \"re kickoff\")")),
        "{refused:?}"
    );
    // A note for an account that isn't the running one: refused, and
    // nothing written.
    let before = fixture.read("time/pat/2026-11.timedot");
    assert_eq!(
        core.set_note("internal:admin".to_string(), "standup".to_string()),
        Err(TimerError::Write {
            message: "Internal · admin is no longer running".to_string()
        })
    );
    assert_eq!(fixture.read("time/pat/2026-11.timedot"), before);
}

#[test]
fn pins_are_the_books_own_and_accounts_rank_as_the_invoicers() {
    let fixture = fixture();
    let core = fixture.opened();
    core.set_pin(3, Some("clients:initech:discovery".to_string()))
        .expect("pin");
    assert_eq!(
        fixture.invoicer_prefs().pinned,
        vec![
            String::new(),
            String::new(),
            "clients:initech:discovery".to_string()
        ]
    );
    let state = core.state();
    assert_eq!(state.slots[2].kind, TimerSlotKind::Pinned);
    assert_eq!(
        state.slots[2].account.as_deref(),
        Some("clients:initech:discovery")
    );
    // Saved under the books, as the Invoicer saves them.
    let text = fixture.global_prefs();
    assert!(text.contains("[ledgers."), "{text}");
    assert!(!text.contains("[time]\npinned"), "{text}");
    core.set_pin(3, None).expect("unpin");
    assert!(fixture.invoicer_prefs().pinned.is_empty());
    assert_eq!(core.state().slots[2].kind, TimerSlotKind::Recent);
    for slot in [0, 6] {
        assert!(matches!(
            core.set_pin(slot, Some("internal:admin".to_string())),
            Err(TimerError::Write { .. })
        ));
    }

    let audit = core.accounts("audit".to_string());
    assert_eq!(
        audit.first(),
        Some(&TimerAccount {
            account: "clients:globex:audit".to_string(),
            label: "Globex · audit".to_string(),
        })
    );
    let all = core.accounts(String::new());
    assert!(all.len() <= 50);
    assert!(all.iter().all(|a| a.account != "internal:old"), "archived");
    // Nothing typed: the recent slots first.
    let recents: Vec<String> = core
        .state()
        .slots
        .iter()
        .filter(|slot| slot.kind == TimerSlotKind::Recent)
        .filter_map(|slot| slot.account.clone())
        .collect();
    assert!(!recents.is_empty());
    assert_eq!(
        all.iter()
            .take(recents.len())
            .map(|a| a.account.clone())
            .collect::<Vec<_>>(),
        recents
    );
}

/// The listener, as a channel.
struct Heard(Mutex<mpsc::Sender<(Option<TimerChange>, TimerState)>>);

impl TimerListener for Heard {
    fn on_change(&self, change: Option<TimerChange>, state: TimerState) {
        let _ = lock(&self.0).send((change, state));
    }
}

#[test]
fn the_watcher_reports_other_apps_writes_and_not_its_own() {
    const QUIET_FOR: Duration = Duration::from_secs(2);
    let fixture = fixture();
    let core = fixture.opened();
    let (sender, heard) = mpsc::channel();
    core.watch(Arc::new(Heard(Mutex::new(sender))));
    std::thread::sleep(Duration::from_millis(300));

    // The Invoicer starts a timer: heard, as a start.
    fixture.invoicer_toggles("clients:acme:advisory", "2026-11-26T13:50:00");
    let (change, state) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    let change = change.expect("a change");
    assert_eq!(change.kind, TimerChangeKind::Started);
    assert!(change.text.starts_with("▶ Started Acme Corp · advisory"));
    assert_eq!(
        state.running.as_ref().map(|r| r.account.as_str()),
        Some("clients:acme:advisory")
    );
    assert_eq!(state.running.map(|r| r.since).as_deref(), Some("13:50"));

    // The Timer's own stop: not reported back.
    let stopped = core.stop().expect("stop").change;
    assert_eq!(stopped.kind, TimerChangeKind::Stopped);
    assert!(
        heard.recv_timeout(QUIET_FOR).is_err(),
        "the Timer's own write came back"
    );

    // The Invoicer again: heard.
    fixture.invoicer_toggles("internal:admin", "2026-11-26T14:00:00");
    let (change, state) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change.map(|c| c.kind), Some(TimerChangeKind::Started));
    assert_eq!(
        state.running.map(|r| r.account).as_deref(),
        Some("internal:admin")
    );

    // Unwatched: silence (the thread is gone, and the listener with it).
    core.unwatch();
    fixture.invoicer_toggles("internal:admin", "2026-11-26T14:10:00");
    assert!(
        heard.recv_timeout(QUIET_FOR).is_err(),
        "heard after unwatch"
    );
}

/// Long enough for a loaded machine; a missing event fails, never hangs.
const HEARD_WITHIN: Duration = Duration::from_secs(20);

/// `members` saved to the global `ui-prefs.toml` by another app (the
/// Invoicer's Settings), apart from the Timer.
fn another_app_saves(fixture: &Fixture, members: &Value) {
    let session = UiPrefsSession::default();
    let ctx =
        invoicer_prefs::global_context(&session, fixture.dirs.config_file(ui_prefs::GLOBAL_FILE));
    let patch = Patch::from_json(&invoicer_prefs::SCHEMA, members).expect("patch");
    ui_prefs::apply(&ctx, &patch).expect("saved");
}

#[test]
fn the_watcher_reports_settings_saved_elsewhere_with_no_change() {
    let fixture = fixture();
    let core = fixture.opened();
    let (sender, heard) = mpsc::channel();
    core.watch(Arc::new(Heard(Mutex::new(sender))));
    std::thread::sleep(Duration::from_millis(300));
    // The Invoicer's Settings: what the running time counts.
    another_app_saves(&fixture, &json!({ "time": { "running-shows": "day" } }));
    let (change, state) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change, None);
    assert_eq!(state, core.state());
    assert_eq!(core.settings().running_shows, RunningShows::Day);
    // And a `[timer]` key.
    another_app_saves(&fixture, &json!({ "timer": { "toast": false } }));
    let (change, _) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change, None);
    assert!(!core.settings().toast);
}

#[test]
fn books_handed_over_with_a_timer_running_are_no_start() {
    let fixture = fixture();
    let core = fixture.opened();
    // Other books, where the Invoicer has a timer running.
    let other = fixture.dir.path().join("other");
    copy_dir(&fixture.root, &other);
    let other_main = other.join("books.journal").to_string_lossy().into_owned();
    let (vault, main) = LocalVault::for_journal(Path::new(&other_main)).expect("vault");
    let time = TimeBooks::open(Arc::new(vault), main).expect("time");
    Tracking {
        books: &time,
        book: None,
        prefs: &fixture.invoicer_prefs(),
        stops: &LastStops::in_dir(fixture.dirs.data_dir.as_deref()),
    }
    .toggle(
        &Target::Account("internal:admin".to_string()),
        &parse_moment("2026-11-26T13:30:00").expect("moment"),
    )
    .expect("started there");
    let (sender, heard) = mpsc::channel();
    core.watch(Arc::new(Heard(Mutex::new(sender))));
    std::thread::sleep(Duration::from_millis(300));
    // The Timer is handed those books: news, not a start.
    another_app_saves(&fixture, &json!({ "timer": { "books": other_main } }));
    let (change, state) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change, None);
    assert_eq!(state.books.as_deref(), Some(other_main.as_str()));
    assert_eq!(
        state.running.map(|running| running.account).as_deref(),
        Some("internal:admin")
    );
}

#[test]
fn the_next_minute_comes_on_the_stretchs_own_minutes() {
    assert!((seconds_to_next_minute(0.0) - 60.0).abs() < 1e-9);
    assert!((seconds_to_next_minute(59.25) - 0.75).abs() < 1e-9);
    assert!((seconds_to_next_minute(61.0) - 59.0).abs() < 1e-9);
    // A start moved into the future: 0m until a minute after it.
    assert!((seconds_to_next_minute(-30.0) - 90.0).abs() < 1e-9);
}

#[test]
fn a_timer_stopped_elsewhere_just_before_a_write_keeps_its_time_and_is_told() {
    const QUIET_FOR: Duration = Duration::from_secs(2);
    let fixture = fixture();
    let core = fixture.opened();
    core.set_pin(1, Some("clients:acme:advisory".to_string()))
        .expect("pin 1");
    core.toggle_slot(1).expect("start");
    let (sender, heard) = mpsc::channel();
    core.watch(Arc::new(Heard(Mutex::new(sender))));
    std::thread::sleep(Duration::from_millis(300));
    // The panel still shows Acme's timer running; the Invoicer stops it
    // (10m banked on its 1h) just as − is pressed.
    fixture.set_clock("2026-11-26T14:10:00");
    fixture.meanwhile_invoicer_toggles(&core, "clients:acme:advisory", "2026-11-26T14:10:00");
    let outcome = core.adjust(-5).expect("adjust");
    // The − found nothing running, and took nothing from the banked time.
    assert_eq!(outcome.change.kind, TimerChangeKind::Nothing);
    assert_eq!(outcome.state.running, None);
    assert_eq!(outcome.state.slots[0].today_minutes, 70);
    // The Invoicer's stop isn't lost from the toasts: told once.
    let (change, state) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    let change = change.expect("the Invoicer's stop");
    assert_eq!(change.kind, TimerChangeKind::Stopped);
    assert_eq!(change.text, "■ Stopped Acme Corp · advisory · 1h 10m");
    assert_eq!(state.running, None);
    assert!(
        heard.recv_timeout(QUIET_FOR).is_err(),
        "reported twice, or the Timer's own write came back"
    );
}

#[test]
fn a_write_saved_but_not_read_back_is_no_failure() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = fixture();
    let core = fixture.opened();
    core.set_pin(1, Some("clients:acme:advisory".to_string()))
        .expect("pin 1");
    let file = fixture.root.join("time/pat/2026-11.timedot");
    let unreadable = file.clone();
    *lock(&core.shared.after_write) = Some(Box::new(move || {
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000))
            .expect("chmod");
    }));
    let outcome = core.toggle_slot(1);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("chmod back");
    // Saved, so no error to press again over (which would stop it).
    let outcome = outcome.expect("the start was saved");
    assert_eq!(outcome.change.kind, TimerChangeKind::Nothing);
    assert!(
        outcome
            .change
            .text
            .starts_with("Saved, but the time files couldn't be read back."),
        "{}",
        outcome.change.text
    );
    assert!(outcome.state.problem.is_some());
    assert!(fixture.read("time/pat/2026-11.timedot").contains("running"));
    // The next look reads it.
    let state = core.state();
    assert_eq!(state.problem, None);
    assert_eq!(
        state.running.map(|run| run.account),
        Some("clients:acme:advisory".to_string())
    );
}

#[test]
fn a_stop_across_midnight_toasts_the_whole_stretch() {
    let fixture = fixture();
    let core = fixture.opened();
    let shows = |running_shows| {
        core.save_settings(TimerSettings {
            running_shows,
            ..core.settings()
        })
        .expect("saves");
    };
    let advisory = "clients:acme:advisory";
    // 23:00 → 00:20 banks 60m on the 26th and 20m on the 27th.
    shows(RunningShows::Session);
    fixture.set_clock("2026-11-26T23:00:00");
    core.toggle_account(advisory.to_string()).expect("start");
    fixture.set_clock("2026-11-27T00:20:00");
    let stopped = core.stop().expect("stop").change;
    assert_eq!(stopped.text, "■ Stopped Acme Corp · advisory · 1h 20m");
    assert_eq!(stopped.stopped_minutes, Some(80));

    // Stopped elsewhere, the watcher's look counts it the same. As the
    // account's figure: what it showed as it stopped, its time on the 27th
    // and the stretch's hour on the 26th (1h 19m at 00:19).
    shows(RunningShows::Account);
    fixture.set_clock("2026-11-27T23:00:00");
    core.toggle_account(advisory.to_string()).expect("start");
    fixture.set_clock("2026-11-28T00:19:00");
    assert_eq!(core.state().title.as_deref(), Some("1h 19m"));
    fixture.invoicer_toggles(advisory, "2026-11-28T00:20:00");
    fixture.set_clock("2026-11-28T00:20:00");
    let (change, state) = core.shared.look().report.expect("a change");
    let change = change.expect("the Invoicer's stop");
    assert_eq!(change.text, "■ Stopped Acme Corp · advisory · 1h 20m");
    assert_eq!(state.running, None);
}

#[cfg(unix)]
#[test]
fn the_watcher_follows_a_time_folder_linked_out_of_the_books() {
    let fixture = fixture();
    // The time files live elsewhere; the books' `time` links to them.
    let elsewhere = fixture.dir.path().join("elsewhere");
    std::fs::rename(fixture.root.join("time"), &elsewhere).expect("move");
    std::os::unix::fs::symlink(&elsewhere, fixture.root.join("time")).expect("link");
    let core = fixture.opened();
    let state = core.state();
    assert_eq!(state.problem, None);
    assert_eq!(state.today_minutes, 75, "read through the link");
    let (sender, heard) = mpsc::channel();
    core.watch(Arc::new(Heard(Mutex::new(sender))));
    std::thread::sleep(Duration::from_millis(300));
    fixture.invoicer_toggles("clients:acme:advisory", "2026-11-26T14:00:00");
    let (change, _) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change.map(|c| c.kind), Some(TimerChangeKind::Started));
}

#[test]
fn the_watcher_finds_books_that_appear_later() {
    let fixture = fixture();
    // The books are on a volume not mounted yet.
    let unmounted = fixture.dir.path().join("unmounted");
    std::fs::rename(&fixture.root, &unmounted).expect("unmount");
    let core = fixture.opened();
    assert!(core.state().problem.is_some());
    let (sender, heard) = mpsc::channel();
    core.watch(Arc::new(Heard(Mutex::new(sender))));
    // Long enough for the watcher to settle what it heard of the setup.
    std::thread::sleep(Duration::from_secs(2));
    std::fs::rename(&unmounted, &fixture.root).expect("mount");
    // News, not a change: the books are there now.
    let (change, state) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change, None);
    assert_eq!(state.problem, None);
    assert_eq!(state.today_minutes, 75);
    // And watched from then on.
    fixture.invoicer_toggles("clients:acme:advisory", "2026-11-26T14:00:00");
    let (change, _) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change.map(|c| c.kind), Some(TimerChangeKind::Started));
}

#[test]
fn the_watcher_hears_books_handed_over_into_a_config_folder_not_made_yet() {
    let fixture = fixture();
    std::fs::remove_dir_all(fixture.dirs.config_dir.as_deref().expect("config"))
        .expect("no config folder yet");
    // No books chosen: nothing to watch but the config folder.
    let core = fixture.core();
    let (sender, heard) = mpsc::channel();
    core.watch(Arc::new(Heard(Mutex::new(sender))));
    std::thread::sleep(Duration::from_millis(300));
    // The Invoicer hands over its books, making the folder if it must.
    another_app_saves(&fixture, &json!({ "timer": { "books": fixture.main } }));
    let (change, state) = heard.recv_timeout(HEARD_WITHIN).expect("heard");
    assert_eq!(change, None);
    assert_eq!(state.books, Some(fixture.main.clone()));
}

#[test]
fn the_books_and_the_pickers_candidates_are_read_again_only_when_changed() {
    let fixture = fixture();
    let core = fixture.opened();
    let shared = &core.shared;
    // Nothing changed: the same opening and the same candidates.
    let open = shared.opened(&fixture.main).expect("opens");
    assert!(Arc::ptr_eq(
        &open,
        &shared.opened(&fixture.main).expect("kept")
    ));
    let candidates = shared.candidates().expect("candidates");
    assert!(Arc::ptr_eq(
        &candidates,
        &shared.candidates().expect("kept")
    ));
    let before = core.state().books_name;

    // A new account declared: the picker lists it.
    let accounts = fixture.root.join("time-accounts.journal");
    let text = std::fs::read_to_string(&accounts).expect("reads");
    std::fs::write(
        &accounts,
        format!("{text}account clients:globex:tax-plan\n"),
    )
    .expect("write");
    assert!(
        core.accounts("tax-plan".to_string())
            .iter()
            .any(|account| account.account == "clients:globex:tax-plan")
    );
    // The Timer's own write: read again.
    let candidates = shared.candidates().expect("candidates");
    core.toggle_account("internal:admin".to_string())
        .expect("start");
    assert!(!Arc::ptr_eq(
        &candidates,
        &shared.candidates().expect("read again")
    ));

    // The main journal retitled: the name follows.
    let main = std::fs::read_to_string(&fixture.main).expect("reads");
    std::fs::write(&fixture.main, format!("; Renamed Books\n\n{main}")).expect("write");
    let after = core.state().books_name;
    assert_ne!(after, before);
    assert_eq!(after.as_deref(), Some("Renamed Books"));
    assert!(!Arc::ptr_eq(
        &open,
        &shared.opened(&fixture.main).expect("read again")
    ));
}
