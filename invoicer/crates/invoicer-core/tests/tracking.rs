//! The tracker as every app drives it ([`Tracking`]), over a private copy of
//! `invoicer/fixtures/time` (clock: 2026-11-26): what a slot press does,
//! slot 0, the last stop kept per machine and read by a second process, and
//! two apps writing the same books at once.

use invoicer_core::time::last_stop::{LastStop, LastStops};
use invoicer_core::time::track::{self, SlotKind};
use invoicer_core::time::tracking::{Target, Tracking};
use invoicer_core::time::{TimeBooks, TimeOpError, TimePrefs, parse_moment};
use ledgeline_core::time::TimeQty;
use ledgeline_core::time::timeclock::Moment;
use ledgeline_core::vault::{LocalVault, Vault};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TODAY: &str = "2026-11-26";
const PAT_FILE: &str = "time/pat/2026-11.timedot";

struct Books {
    dir: tempfile::TempDir,
    root: PathBuf,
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

fn books() -> Books {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/time"),
        &root,
    );
    Books { dir, root }
}

impl Books {
    /// The books as one app opens them: its own vault and time book, as a
    /// second process would.
    fn open(&self) -> TimeBooks {
        let (vault, main) =
            LocalVault::for_journal(&self.root.join("books.journal")).expect("vault");
        let vault: Arc<dyn Vault> = Arc::new(vault);
        TimeBooks::open(vault, main).expect("time")
    }

    /// The machine's data folder (where the last stops live).
    fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    /// The last stops as one app opens them.
    fn stops(&self) -> LastStops {
        LastStops::in_dir(Some(&self.data_dir()))
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.root.join(relative)).expect("reads")
    }
}

/// Pat, with slot 1 and 2 pinned (3–9 fill from recents).
fn pat() -> TimePrefs {
    TimePrefs {
        person: Some("pat".to_string()),
        pinned: vec![
            "clients:acme:advisory".to_string(),
            "clients:globex:audit".to_string(),
        ],
        ..TimePrefs::default()
    }
}

fn at(text: &str) -> Moment {
    parse_moment(text).expect("moment")
}

fn account(name: &str) -> Target {
    Target::Account(name.to_string())
}

/// Pat's banked minutes on `account` today, read from disk.
fn banked(time: &TimeBooks, account: &str) -> i64 {
    let book = time.require().expect("book");
    track::day_totals(&book, Some("pat"), TODAY)
        .by_account
        .get(account)
        .copied()
        .unwrap_or(TimeQty::ZERO)
        .round_minutes()
}

#[test]
fn a_running_slot_toggles_off_and_any_other_slot_switches() {
    let books = books();
    let time = books.open();
    let (prefs, stops) = (pat(), books.stops());
    let tracking = Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    };
    let started = tracking
        .toggle(&Target::Slot(1), &at("2026-11-26T14:00:00"))
        .expect("start");
    assert_eq!(
        started.written.done.started.as_deref(),
        Some("clients:acme:advisory")
    );
    assert!(started.written.done.stopped.is_none());
    // Another slot switches: one save stops the first and starts the second.
    let switched = tracking
        .toggle(&Target::Slot(2), &at("2026-11-26T14:30:00"))
        .expect("switch");
    let stopped = switched.written.done.stopped.as_ref().expect("stopped");
    assert_eq!(stopped.account, "clients:acme:advisory");
    assert_eq!(stopped.days, vec![(TODAY.to_string(), 30)]);
    assert_eq!(
        switched.written.done.started.as_deref(),
        Some("clients:globex:audit")
    );
    assert_eq!(switched.written.saved.len(), 1);
    assert_eq!(banked(&time, "clients:acme:advisory"), 90);
    // The running slot toggles off.
    let off = tracking
        .toggle(&Target::Slot(2), &at("2026-11-26T15:00:00"))
        .expect("stop");
    assert_eq!(
        off.written
            .done
            .stopped
            .as_ref()
            .map(|s| s.account.as_str()),
        Some("clients:globex:audit")
    );
    assert!(off.written.done.started.is_none());
    assert!(!books.read(PAT_FILE).contains("running"));
    // Each stop was kept as the last stop, the latest winning.
    assert_eq!(
        tracking.last_stop(),
        Some(LastStop {
            at: at("2026-11-26T15:00:00"),
            account: "clients:globex:audit".to_string(),
        })
    );
    assert!(off.warnings.is_empty(), "{:?}", off.warnings);
}

#[test]
fn an_empty_slot_is_an_error_and_writes_nothing() {
    let books = books();
    let time = books.open();
    let (prefs, stops) = (pat(), books.stops());
    let tracking = Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    };
    let before = books.read(PAT_FILE);
    // Slot 0 holds nothing until an account is chosen through Other….
    let empty = tracking
        .toggle(&Target::Slot(0), &at("2026-11-26T14:00:00"))
        .expect_err("empty");
    assert!(matches!(empty, TimeOpError::SlotEmpty(0)), "{empty:?}");
    assert_eq!(empty.code(), "conflict");
    assert!(empty.to_string().contains("slot 0 is empty"), "{empty}");
    for target in [Target::Slot(10), account("  ")] {
        let refused = tracking
            .start(&target, &at("2026-11-26T14:00:00"))
            .expect_err("refused");
        assert!(
            matches!(refused, TimeOpError::BadRequest(_)),
            "{target:?}: {refused:?}"
        );
    }
    assert_eq!(books.read(PAT_FILE), before);
    assert_eq!(tracking.last_stop(), None);
}

#[test]
fn slot_0_remembers_an_account_started_by_name_outside_the_slots() {
    let books = books();
    let time = books.open();
    let stops = books.stops();
    let mut prefs = pat();
    let now = at("2026-11-26T14:00:00");
    {
        let tracking = Tracking {
            books: &time,
            book: None,
            prefs: &prefs,
            stops: &stops,
        };
        // Chosen by name, in no slot (every account used so far fills 3–9):
        // slot 0's from now on.
        let chosen = tracking
            .toggle(&account("clients:initech:roadmap"), &now)
            .expect("start");
        assert_eq!(
            chosen.remember_other.as_deref(),
            Some("clients:initech:roadmap")
        );
        // By name but already in slot 1: slot 0 stays.
        let pinned = tracking
            .toggle(&account("clients:acme:advisory"), &now)
            .expect("switch");
        assert_eq!(
            pinned.written.done.started.as_deref(),
            Some("clients:acme:advisory")
        );
        assert_eq!(pinned.remember_other, None);
        // A start that starts nothing (it already runs) remembers nothing.
        let again = tracking
            .start(&account("clients:acme:advisory"), &now)
            .expect("idempotent");
        assert!(again.written.done.started.is_none());
        assert_eq!(again.remember_other, None);
        // Stopping never does.
        let stopped = tracking.stop(&now, false).expect("stop");
        assert_eq!(stopped.remember_other, None);
    }
    // Slot 0, pressed as a slot, starts its account and keeps it.
    prefs.other = Some("clients:initech:roadmap".to_string());
    let tracking = Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    };
    let state = tracking.state(&now).expect("state");
    let slot0 = state.slots.iter().find(|s| s.key == 0).expect("slot 0");
    assert_eq!(slot0.kind, SlotKind::Other);
    assert_eq!(slot0.account.as_deref(), Some("clients:initech:roadmap"));
    let pressed = tracking.toggle(&Target::Slot(0), &now).expect("slot 0");
    assert_eq!(
        pressed.written.done.started.as_deref(),
        Some("clients:initech:roadmap")
    );
    assert_eq!(pressed.remember_other, None);
    // Started by name while it sits in slot 0 only: still outside 1–9.
    tracking.stop(&now, true).expect("discard");
    let by_name = tracking
        .start(&account("clients:initech:roadmap"), &now)
        .expect("start");
    assert_eq!(
        by_name.remember_other.as_deref(),
        Some("clients:initech:roadmap")
    );
}

#[test]
fn the_last_stop_is_shared_by_two_processes() {
    let books = books();
    let prefs = pat();
    // One app stops the timer…
    {
        let (time, stops) = (books.open(), books.stops());
        let tracking = Tracking {
            books: &time,
            book: None,
            prefs: &prefs,
            stops: &stops,
        };
        tracking
            .start(
                &account("clients:acme:tax-return"),
                &at("2026-11-26T13:00:00"),
            )
            .expect("start");
        tracking
            .stop(&at("2026-11-26T13:40:20"), false)
            .expect("stop");
    }
    assert!(books.data_dir().join("invoicer-last-stops.toml").is_file());
    // …another, opened separately, knows where.
    let (time, stops) = (books.open(), books.stops());
    let tracking = Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    };
    assert_eq!(
        tracking.last_stop(),
        Some(LastStop {
            at: at("2026-11-26T13:40:20"),
            account: "clients:acme:tax-return".to_string(),
        })
    );
    let state = tracking.state(&at("2026-11-26T14:00:00")).expect("state");
    assert_eq!(
        state.last.as_ref().map(|l| l.account.as_str()),
        Some("clients:acme:tax-return")
    );
    // Its snap starts where that stop ended (a timedot file records no
    // end times of its own).
    tracking
        .start(&Target::Slot(2), &at("2026-11-26T14:10:00"))
        .expect("start");
    let snapped = tracking
        .snap(None, &at("2026-11-26T14:11:00"))
        .expect("snap");
    assert_eq!(
        snapped.written.done.since.as_deref(),
        Some("2026-11-26T13:40:20")
    );
    // A stop from another day is no start for today.
    let tomorrow = tracking
        .snap(None, &at("2026-11-27T09:00:00"))
        .expect_err("yesterday's stop");
    assert_eq!(tomorrow.code(), "conflict");
    // Each person has their own.
    let riley = TimePrefs {
        person: Some("riley".to_string()),
        ..TimePrefs::default()
    };
    let theirs = Tracking {
        prefs: &riley,
        ..tracking
    };
    assert_eq!(theirs.last_stop(), None);
}

#[test]
fn two_apps_writing_the_same_books_retry_and_lose_nothing() {
    let books = books();
    let prefs = pat();
    // The Invoicer's server holds the book it read before the Timer wrote.
    let server = books.open();
    let server_stops = books.stops();
    let cached = server.require().expect("book");
    // Ledgeline Timer, another process, starts slot 1.
    let timer = books.open();
    let timer_stops = books.stops();
    let timer_tracking = Tracking {
        books: &timer,
        book: None,
        prefs: &prefs,
        stops: &timer_stops,
    };
    timer_tracking
        .toggle(&Target::Slot(1), &at("2026-11-26T09:00:00"))
        .expect("timer starts");
    // The server's press, from its stale cache: the revision check reads the
    // file again, so it switches from what the Timer started.
    let server_tracking = Tracking {
        books: &server,
        book: Some(&cached),
        prefs: &prefs,
        stops: &server_stops,
    };
    let switched = server_tracking
        .toggle(&account("internal:admin"), &at("2026-11-26T09:30:00"))
        .expect("server switches");
    assert!(switched.written.retried);
    assert_eq!(
        switched
            .written
            .done
            .stopped
            .as_ref()
            .map(|s| s.account.as_str()),
        Some("clients:acme:advisory")
    );
    assert_eq!(banked(&server, "clients:acme:advisory"), 90);
    let text = books.read(PAT_FILE);
    assert!(
        text.contains("running internal:admin  since 09:30:00"),
        "{text}"
    );
    assert_eq!(text.matches("running").count(), 1, "{text}");
    timer_tracking
        .stop(&at("2026-11-26T10:00:00"), false)
        .expect("timer stops");
    assert_eq!(banked(&timer, "internal:admin"), 15 + 30);

    // Both pressing at once, many times: every press lands.
    let rounds = 12;
    std::thread::scope(|scope| {
        for (who, target) in [
            ("server", "clients:globex:audit"),
            ("timer", "clients:acme:travel"),
        ] {
            let (books, prefs) = (&books, &prefs);
            scope.spawn(move || {
                let time = books.open();
                let stops = books.stops();
                let cached = time.require().expect("book");
                let tracking = Tracking {
                    books: &time,
                    book: (who == "server").then_some(&cached),
                    prefs,
                    stops: &stops,
                };
                for round in 0..rounds {
                    tracking
                        .adjust(&account(target), Some(1), &at("2026-11-26T11:00:00"))
                        .unwrap_or_else(|e| panic!("{who} round {round}: {e}"));
                }
            });
        }
    });
    let after = books.open();
    assert_eq!(banked(&after, "clients:globex:audit"), rounds);
    assert_eq!(banked(&after, "clients:acme:travel"), rounds);
    assert_eq!(banked(&after, "clients:acme:advisory"), 90);
    assert_eq!(banked(&after, "internal:admin"), 45);
}

#[test]
fn a_discard_is_no_last_stop() {
    let books = books();
    let (time, prefs, stops) = (books.open(), pat(), books.stops());
    let tracking = Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    };
    tracking
        .start(
            &account("clients:acme:tax-return"),
            &at("2026-11-26T13:00:00"),
        )
        .expect("start");
    tracking
        .stop(&at("2026-11-26T13:40:20"), false)
        .expect("stop");
    // A timer started by mistake and discarded ended nothing.
    tracking
        .start(
            &account("clients:initech:roadmap"),
            &at("2026-11-26T13:50:00"),
        )
        .expect("start");
    let discarded = tracking
        .stop(&at("2026-11-26T13:55:00"), true)
        .expect("discard");
    assert!(discarded.warnings.is_empty(), "{:?}", discarded.warnings);
    assert_eq!(
        tracking.last_stop(),
        Some(LastStop {
            at: at("2026-11-26T13:40:20"),
            account: "clients:acme:tax-return".to_string(),
        })
    );
    let state = tracking.state(&at("2026-11-26T14:00:00")).expect("state");
    assert_eq!(
        state.last.as_ref().map(|l| l.account.as_str()),
        Some("clients:acme:tax-return")
    );
    // Snap still goes back to the real stop.
    tracking
        .start(&Target::Slot(2), &at("2026-11-26T14:10:00"))
        .expect("start");
    let snapped = tracking
        .snap(None, &at("2026-11-26T14:11:00"))
        .expect("snap");
    assert_eq!(
        snapped.written.done.since.as_deref(),
        Some("2026-11-26T13:40:20")
    );
}

#[test]
fn the_resume_hint_outlives_a_last_stop_with_no_line() {
    let books = books();
    let (time, prefs, stops) = (books.open(), pat(), books.stops());
    let tracking = Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    };
    // Under 30 s banks nothing: the last stop names an account with no line.
    tracking
        .start(
            &account("clients:initech:roadmap"),
            &at("2026-11-26T13:50:00"),
        )
        .expect("start");
    tracking
        .stop(&at("2026-11-26T13:50:10"), false)
        .expect("stop");
    assert_eq!(
        tracking.last_stop().map(|stop| stop.account),
        Some("clients:initech:roadmap".to_string())
    );
    let state = tracking.state(&at("2026-11-26T14:00:00")).expect("state");
    // The latest line instead: today's last.
    assert_eq!(
        state
            .last
            .as_ref()
            .map(|l| (l.account.as_str(), l.date.as_str())),
        Some(("internal:admin", TODAY))
    );
}

#[test]
fn a_timeclock_snap_takes_the_later_end_a_sync_brought_in() {
    let books = books();
    let settings = books.read("ledgeline.toml");
    std::fs::write(
        books.root.join("ledgeline.toml"),
        format!(
            "{settings}\n[time]\ntrack-file = \"clock/{{person}}.timeclock\"\nrecord = \"timeclock\"\n"
        ),
    )
    .expect("settings");
    let (time, prefs, stops) = (books.open(), pat(), books.stops());
    let here = Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    };
    here.start(&account("internal:admin"), &at("2026-11-26T09:00:00"))
        .expect("start");
    here.stop(&at("2026-11-26T10:00:00"), false).expect("stop");
    // Another machine, its own last stops, works 10:30–11:00 in the same
    // file (synced in).
    {
        let (time, stops) = (
            books.open(),
            LastStops::in_dir(Some(&books.dir.path().join("other-machine"))),
        );
        let there = Tracking {
            books: &time,
            book: None,
            prefs: &prefs,
            stops: &stops,
        };
        there
            .start(
                &account("clients:acme:advisory"),
                &at("2026-11-26T10:30:00"),
            )
            .expect("start there");
        there
            .stop(&at("2026-11-26T11:00:00"), false)
            .expect("stop there");
    }
    // This machine remembers its own 10:00 stop, but the file's 11:00 end
    // is later: snap goes there.
    here.start(&Target::Slot(2), &at("2026-11-26T11:10:00"))
        .expect("start");
    let snapped = here.snap(None, &at("2026-11-26T11:11:00")).expect("snap");
    assert_eq!(
        snapped.written.done.since.as_deref(),
        Some("2026-11-26T11:00:00")
    );
}
