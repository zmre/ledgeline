//! Ledgeline Timer's surface (feature `timer`): [`TimerCore`], the engine of
//! the macOS menu bar timer, over `invoicer_core::time`. No web server, no
//! MBR, no invoices.
//!
//! **The files are the truth.** Nothing about the timer is kept in memory:
//! every call reads the books' time files (and `ui-prefs.toml`) afresh, and
//! every write goes through [`Tracking`], the tracker the Invoicer's routes
//! and its `time` command line use, so a slot, slot 0 and *start where the
//! last entry ended* mean the same in all three. Two apps writing at once both
//! land (the tracker's write lock and the files' revision check).
//!
//! - **Settings**: `[timer]` and `time.running-shows` in the global
//!   `ui-prefs.toml`, through the invoicer's schema with no ledger in the
//!   context, so nothing is ever written to a `ledgeline.toml`.
//! - **The books' own**: the person, the step, the pins and slot 0, read and
//!   saved as the Invoicer does for the same books (pins and slot 0 under
//!   the main journal's key).
//! - **The last stop**: the per-machine file the Invoicer and its command
//!   line share, in the app's data folder.
//! - **Figures**: whole minutes as `time.running-shows` counts them
//!   (`invoicer_core::time::shows`), the rule the Invoicer's lamp follows,
//!   so the menu bar and the Invoicer agree.
//! - **Watching**: [`TimerCore::watch`] runs its own watcher on the books'
//!   folder and `ui-prefs.toml` and reports what changed since this
//!   `TimerCore` last looked; its own writes update what it last saw, so they
//!   are never reported back.
//!
//! The UniFFI exports are Apple targets only, as the rest of the crate's.

mod accounts;
mod watch;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{NaiveDateTime, Timelike as _};
use invoicer_core::prefs::{self as invoicer_prefs, TIMER_HOTKEY_DEFAULT};
use invoicer_core::time::last_stop::LastStops;
use invoicer_core::time::shows::{self, Figures};
use invoicer_core::time::track::{self, SlotKind, TrackState};
use invoicer_core::time::tracking::{Target, Tracked, Tracking};
use invoicer_core::time::{TimeBooks, TimeOpError, TimePrefs, parse_moment, seconds_of};
use ledgeline_core::time::timeclock::Moment;
use ledgeline_core::ui_prefs::{self as ui_prefs, Patch, UiPrefsSession};
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use ledgeline_shell::AppDirs;
use serde_json::{Value, json};

use watch::Watch;

/// What the log lines start with.
const LOG_PREFIX: &str = "ledgeline-timer";

/// What [`TimerChange::text`] says when nothing runs.
const NO_TIMER: &str = "No active timer";

/// The pins: slots 1 to this.
const PINS: u8 = 5;

/// The local clock, as the time files write it.
type Clock = Arc<dyn Fn() -> NaiveDateTime + Send + Sync>;

/// Ledgeline Timer's settings: `[timer]` and `time.running-shows` in the
/// global `ui-prefs.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct TimerSettings {
    /// The books' main journal, absolute (`timer.books`).
    pub books: Option<String>,
    /// The activation key (`timer.hotkey`; `ctrl+alt+cmd+t` when unset).
    pub hotkey: String,
    /// Digits and the panel's keys work without opening the panel first
    /// (`timer.direct-keys`).
    pub direct_keys: bool,
    /// A toast on every start, stop and switch (`timer.toast`).
    pub toast: bool,
    /// What the running timer's figure counts (`time.running-shows`, shared
    /// with the Invoicer).
    pub running_shows: RunningShows,
}

/// What a running timer's figure counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Enum))]
pub enum RunningShows {
    /// The running account's time today (the default).
    #[default]
    Account,
    /// Everything tracked today.
    Day,
    /// Only this stretch.
    Session,
}

impl From<shows::RunningShows> for RunningShows {
    fn from(shows: shows::RunningShows) -> Self {
        match shows {
            shows::RunningShows::Account => Self::Account,
            shows::RunningShows::Day => Self::Day,
            shows::RunningShows::Session => Self::Session,
        }
    }
}

impl From<RunningShows> for shows::RunningShows {
    fn from(shows: RunningShows) -> Self {
        match shows {
            RunningShows::Account => Self::Account,
            RunningShows::Day => Self::Day,
            RunningShows::Session => Self::Session,
        }
    }
}

/// The tracker as the menu shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct TimerState {
    /// The books' main journal, absolute, as chosen.
    pub books: Option<String>,
    /// Their short name: the main journal's title, else its folder's name.
    pub books_name: Option<String>,
    /// Whether time tracking is set up in these books.
    pub configured: bool,
    /// Why the books can't be used, in plain words (none chosen, missing,
    /// unreadable). `None` when they can, set up or not.
    pub problem: Option<String>,
    /// Who is tracking (`time.person`).
    pub person: Option<String>,
    /// The `+`/`−` step, in minutes.
    pub step: i64,
    /// Slots 1–9, then 0, as the Invoicer orders them.
    pub slots: Vec<TimerSlot>,
    /// My running timer.
    pub running: Option<TimerRunning>,
    /// Everything I tracked today, in whole minutes (the running stretch's
    /// reached minutes included).
    pub today_minutes: i64,
}

/// One slot.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct TimerSlot {
    /// 1–9, or 0.
    pub key: u8,
    /// Pinned, filled from recents, or slot 0.
    pub kind: TimerSlotKind,
    /// `None` for an empty slot.
    pub account: Option<String>,
    /// For people: `Acme Corp · website`.
    pub label: Option<String>,
    /// My time on it today in rounded minutes, plus the running stretch's
    /// reached minutes when it runs (the Invoicer's slot figure).
    pub today_minutes: i64,
    /// Whether it is the running one.
    pub running: bool,
}

/// What kind of slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Enum))]
pub enum TimerSlotKind {
    /// A pin (slots 1–5).
    Pinned,
    /// Filled from recently used accounts.
    Recent,
    /// Slot 0: the account last chosen through Other….
    Other,
}

impl From<SlotKind> for TimerSlotKind {
    fn from(kind: SlotKind) -> Self {
        match kind {
            SlotKind::Pinned => Self::Pinned,
            SlotKind::Recent => Self::Recent,
            SlotKind::Other => Self::Other,
        }
    }
}

/// My running timer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct TimerRunning {
    /// The account.
    pub account: String,
    /// For people.
    pub label: String,
    /// The slot holding it, if any.
    pub slot: Option<u8>,
    /// When it started, local time: `14:05`.
    pub since: String,
    /// This stretch's reached minutes.
    pub session_minutes: i64,
    /// The figure `time.running-shows` counts: what [`TimerCore::title`]
    /// writes.
    pub shown_minutes: i64,
    /// Today's note on its line.
    pub note: Option<String>,
}

/// What a write (or someone else's, seen by the watcher) changed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct TimerChange {
    /// What happened.
    pub kind: TimerChangeKind,
    /// The label of the account started.
    pub started: Option<String>,
    /// The label of the account stopped.
    pub stopped: Option<String>,
    /// What the stopped timer came to, in minutes, as `time.running-shows`
    /// counts.
    pub stopped_minutes: Option<i64>,
    /// The slot of the account started (else the one adjusted, snapped or
    /// stopped).
    pub slot: Option<u8>,
    /// The toast's line.
    pub text: String,
}

/// What a [`TimerChange`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Enum))]
pub enum TimerChangeKind {
    /// A timer started with none running.
    Started,
    /// The running timer stopped.
    Stopped,
    /// The running timer stopped and another started, in one save.
    Switched,
    /// The running timer's start moved by `+`/`−`.
    Adjusted,
    /// The running timer's start moved to where the last entry ended.
    Snapped,
    /// Nothing (nothing was running).
    Nothing,
}

/// An account, for Other… and the pin pickers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct TimerAccount {
    /// The account.
    pub account: String,
    /// For people.
    pub label: String,
}

/// Why a call was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Error))]
pub enum TimerError {
    /// `timer.books` is not set.
    #[error("No books chosen")]
    NoBooks,
    /// The books have no time roll-up yet.
    #[error("Time tracking isn't set up in these books")]
    NotSetUp,
    /// A slot with no account in it.
    #[error("Slot {slot} is empty")]
    SlotEmpty {
        /// The slot.
        slot: u8,
    },
    /// The books can't be opened or read.
    #[error("{message}")]
    Books {
        /// Why, in plain words.
        message: String,
    },
    /// The write was refused, or failed.
    #[error("{message}")]
    Write {
        /// Why, in plain words.
        message: String,
    },
}

/// The Timer's side of [`TimerCore::watch`].
#[cfg_attr(target_vendor = "apple", uniffi::export(with_foreign))]
pub trait TimerListener: Send + Sync {
    /// `change` is `Some` when what's running changed (started, stopped,
    /// switched); the Timer toasts it. `state` is the new state.
    fn on_change(&self, change: Option<TimerChange>, state: TimerState);
}

/// The menu bar timer's engine. See the [module docs](self).
#[cfg_attr(target_vendor = "apple", derive(uniffi::Object))]
pub struct TimerCore {
    shared: Arc<Shared>,
    /// The running watcher, if any.
    watch: Mutex<Option<Watch>>,
}

#[cfg_attr(target_vendor = "apple", uniffi::export)]
impl TimerCore {
    /// Read `[timer]` and `[time]` from `ui-prefs.toml` in the usual config
    /// folder (`AppDirs::from_env()`), the books being `timer.books`. Missing
    /// or unreadable books are not an error here: [`Self::state`] says so.
    #[cfg_attr(target_vendor = "apple", uniffi::constructor)]
    #[must_use]
    pub fn open() -> Arc<Self> {
        Self::with_dirs(AppDirs::from_env())
    }

    /// The settings as saved (defaults for what isn't).
    #[must_use]
    pub fn settings(&self) -> TimerSettings {
        self.shared.settings()
    }

    /// Save every field to the global `ui-prefs.toml`; a different `books`
    /// opens those books (and moves the watcher to them).
    ///
    /// # Errors
    /// [`TimerError::Books`] for books not named by an absolute path;
    /// [`TimerError::Write`] when the file can't be written.
    pub fn save_settings(&self, settings: TimerSettings) -> Result<(), TimerError> {
        let books = settings
            .books
            .as_deref()
            .map(str::trim)
            .filter(|books| !books.is_empty());
        if let Some(books) = books.filter(|books| !Path::new(books).is_absolute()) {
            return Err(TimerError::Books {
                message: format!("{books}: choose the books' main journal by its full path"),
            });
        }
        let shared = &self.shared;
        let _writing = lock(&shared.writes);
        let moved = shared.settings().books.as_deref() != books;
        let running_shows = shows::RunningShows::from(settings.running_shows);
        shared.save_global(&json!({
            "timer": {
                "books": books,
                "hotkey": settings.hotkey.trim(),
                "direct-keys": settings.direct_keys,
                "toast": settings.toast,
            },
            "time": { "running-shows": running_shows.name() },
        }))?;
        shared.saw(&shared.snapshot(&(shared.clock)()));
        if moved && let Some(watch) = lock(&self.watch).as_ref() {
            watch.repoint();
        }
        Ok(())
    }

    /// The tracker now.
    #[must_use]
    pub fn state(&self) -> TimerState {
        self.shared.snapshot(&(self.shared.clock)()).state
    }

    /// The running slot stops; any other slot starts (switching when
    /// something runs). 0 is slot 0 (the Other… account).
    ///
    /// # Errors
    /// [`TimerError::SlotEmpty`], [`TimerError::NoBooks`],
    /// [`TimerError::NotSetUp`], [`TimerError::Books`], [`TimerError::Write`].
    pub fn toggle_slot(&self, slot: u8) -> Result<TimerChange, TimerError> {
        self.act(&Action::Toggle(Target::Slot(slot)))
    }

    /// Other…: toggle `account`; remembered as slot 0 when no slot 1–9 holds
    /// it.
    ///
    /// # Errors
    /// As [`Self::toggle_slot`].
    pub fn toggle_account(&self, account: String) -> Result<TimerChange, TimerError> {
        self.act(&Action::Toggle(Target::Account(account)))
    }

    /// Stop the running timer, banking its time. Nothing runs: a
    /// [`TimerChangeKind::Nothing`] change.
    ///
    /// # Errors
    /// As [`Self::toggle_slot`].
    pub fn stop(&self) -> Result<TimerChange, TimerError> {
        self.act(&Action::Stop)
    }

    /// Signed minutes on the running account (the panel's `+`/`−` pass
    /// ±step): its start moves back (or on). Nothing runs: a
    /// [`TimerChangeKind::Nothing`] change.
    ///
    /// # Errors
    /// As [`Self::toggle_slot`].
    pub fn adjust(&self, minutes: i64) -> Result<TimerChange, TimerError> {
        self.act(&Action::Adjust(minutes))
    }

    /// Start where the last entry ended (the Invoicer's `_`): the last stop
    /// on this machine, the same day, else (timeclock) the end of my latest
    /// session.
    ///
    /// # Errors
    /// [`TimerError::Write`] when no earlier end is known; as
    /// [`Self::toggle_slot`].
    pub fn snap(&self) -> Result<TimerChange, TimerError> {
        self.act(&Action::Snap)
    }

    /// Set the running entry's note (today's note on its line).
    ///
    /// # Errors
    /// [`TimerError::Write`] when nothing runs or the note can't be written
    /// as it is (a `tag:` hledger would read, with a suggestion); as
    /// [`Self::toggle_slot`].
    pub fn set_note(&self, note: String) -> Result<(), TimerError> {
        self.act(&Action::Note(note)).map(drop)
    }

    /// For Other… and the pin pickers: best match first, at most 50. With
    /// nothing typed: slot 0's account, the recent slots', then the rest A–Z;
    /// typed: the Invoicer's segment-aware match, recent accounts first among
    /// equally good ones. Archived accounts are left out.
    #[must_use]
    pub fn accounts(&self, query: String) -> Vec<TimerAccount> {
        self.shared.accounts(&query)
    }

    /// Pin `account` in slot 1–5 of the open books (per books, shared with
    /// the Invoicer). `None` clears the pin.
    ///
    /// # Errors
    /// [`TimerError::Write`] for another slot, an account name hledger can't
    /// read, or a file that can't be written; [`TimerError::NoBooks`],
    /// [`TimerError::Books`].
    pub fn set_pin(&self, slot: u8, account: Option<String>) -> Result<(), TimerError> {
        if !(1..=PINS).contains(&slot) {
            return Err(write_error(format!("Pins are slots 1–{PINS}")));
        }
        let account = account
            .as_deref()
            .map(str::trim)
            .filter(|account| !account.is_empty());
        if let Some(account) = account {
            ledgeline_core::time::check_account(account)
                .map_err(|error| write_error(error.to_string()))?;
        }
        let shared = &self.shared;
        let _writing = lock(&shared.writes);
        let open = shared.chosen()?;
        let mut pinned = shared.time_prefs(&open).pinned;
        let at = usize::from(slot - 1);
        if pinned.len() <= at {
            pinned.resize(at + 1, String::new());
        }
        pinned[at] = account.unwrap_or_default().to_string();
        while pinned.last().is_some_and(String::is_empty) {
            pinned.pop();
        }
        shared.save_books(&open, &json!({ "pinned": pinned }))?;
        shared.saw(&shared.snapshot(&(shared.clock)()));
        Ok(())
    }

    /// The menu bar text for the running timer, per `time.running-shows`:
    /// `0m`, `23m`, `1h 23m`. `None` when nothing runs.
    #[must_use]
    pub fn title(&self) -> Option<String> {
        let snapshot = self.shared.snapshot(&(self.shared.clock)());
        snapshot
            .state
            .running
            .map(|running| shows::minutes_text(running.shown_minutes))
    }

    /// Seconds until [`Self::title`] changes (the running stretch reaches
    /// its next minute). `None` when nothing runs.
    #[must_use]
    pub fn seconds_to_next_minute(&self) -> Option<f64> {
        self.shared
            .snapshot(&(self.shared.clock)())
            .stretch
            .map(seconds_to_next_minute)
    }

    /// Call `listener` (on a background thread) when the books' tracker
    /// changes on disk, from anywhere: the Invoicer, the command line,
    /// another device. This Timer's own writes are not reported again.
    /// Replaces any listener.
    pub fn watch(&self, listener: Arc<dyn TimerListener>) {
        let watch = watch::spawn(Arc::clone(&self.shared), listener);
        // The old watcher (if any) stops as it drops.
        *lock(&self.watch) = Some(watch);
    }

    /// Stop watching. A call already under way may still arrive.
    pub fn unwatch(&self) {
        lock(&self.watch).take();
    }
}

impl TimerCore {
    /// Over `dirs` (its config folder for `ui-prefs.toml`, its data folder
    /// for the last stop) on the local clock.
    pub(crate) fn with_dirs(dirs: AppDirs) -> Arc<Self> {
        Self::with_clock(dirs, Arc::new(|| chrono::Local::now().naive_local()))
    }

    /// Over `dirs` on `clock`.
    pub(crate) fn with_clock(dirs: AppDirs, clock: Clock) -> Arc<Self> {
        let stops = LastStops::in_dir(dirs.data_dir.as_deref());
        Arc::new(Self {
            shared: Arc::new(Shared {
                dirs,
                session: UiPrefsSession::default(),
                stops,
                clock,
                writes: Mutex::new(()),
                seen: Mutex::new(None),
            }),
            watch: Mutex::new(None),
        })
    }

    /// One tracker write: under the write lock, from the state before it to
    /// the state after, what it changed.
    fn act(&self, action: &Action) -> Result<TimerChange, TimerError> {
        let shared = &self.shared;
        let _writing = lock(&shared.writes);
        let now = (shared.clock)();
        let moment = moment_of(&now);
        let open = shared.chosen()?;
        let prefs = shared.time_prefs(&open);
        if !open.time.is_set_up() {
            return Err(TimerError::NotSetUp);
        }
        let before = shared.snapshot_of(&open, &prefs, &now);
        let tracking = Tracking {
            books: &open.time,
            book: None,
            prefs: &prefs,
            stops: &shared.stops,
        };
        let running = before.run.as_ref();
        // `None`: a note, which starts or stops nothing.
        let tracked: Option<Tracked> = match (action, running) {
            (Action::Toggle(target), _) => tracking.toggle(target, &moment).map(Some),
            (Action::Stop | Action::Adjust(_) | Action::Snap, None) => {
                return Ok(TimerChange::nothing());
            }
            (Action::Note(_), None) => return Err(write_error(NO_TIMER.to_string())),
            (Action::Stop, Some(_)) => tracking.stop(&moment, false).map(Some),
            (Action::Adjust(minutes), Some(run)) => tracking
                .adjust(
                    &Target::Account(run.account.clone()),
                    Some(*minutes),
                    &moment,
                )
                .map(Some),
            (Action::Snap, Some(_)) => tracking.snap(None, &moment).map(Some),
            (Action::Note(note), Some(run)) => tracking
                .note(&Target::Account(run.account.clone()), &moment.date, note)
                .map(|_| None),
        }
        .map_err(timer_error)?;
        for warning in tracked.iter().flat_map(|tracked| &tracked.warnings) {
            eprintln!("{LOG_PREFIX}: {warning}");
        }
        let remember = tracked.and_then(|tracked| tracked.remember_other);
        let prefs = match &remember {
            Some(account) => {
                if let Err(error) = shared.save_books(&open, &json!({ "other": account })) {
                    eprintln!("{LOG_PREFIX}: slot 0 wasn't saved: {error}");
                }
                shared.time_prefs(&open)
            }
            None => prefs,
        };
        let after = shared.snapshot_of(&open, &prefs, &now);
        shared.saw(&after);
        Ok(change_of(action, before.run.as_ref(), &after))
    }
}

/// A tracker write.
#[derive(Debug)]
enum Action {
    Toggle(Target),
    Stop,
    Adjust(i64),
    Snap,
    Note(String),
}

/// What every call reads and the watcher's thread shares.
struct Shared {
    dirs: AppDirs,
    /// Files only (never the browser's memory).
    session: UiPrefsSession,
    stops: LastStops,
    clock: Clock,
    /// Held across a write and the state it leaves (and across the watcher's
    /// look), so the watcher never takes a write half done for someone
    /// else's.
    writes: Mutex<()>,
    /// What this `TimerCore` last saw: the watcher reports only what differs.
    seen: Mutex<Option<Seen>>,
}

/// The open books.
struct Open {
    /// The main journal as chosen.
    path: String,
    time: TimeBooks,
    vault: Arc<dyn Vault>,
    main: VaultPath,
}

impl Shared {
    fn global_file(&self) -> Option<PathBuf> {
        self.dirs.config_file(ui_prefs::GLOBAL_FILE)
    }

    /// The global preferences (no ledger: `ledgeline.toml` never enters).
    fn global_prefs(&self) -> Value {
        let ctx = invoicer_prefs::global_context(&self.session, self.global_file());
        ui_prefs::current(&ctx).prefs().clone()
    }

    fn settings(&self) -> TimerSettings {
        settings_of(&self.global_prefs())
    }

    /// `members` saved to the global `ui-prefs.toml`.
    fn save_global(&self, members: &Value) -> Result<(), TimerError> {
        let patch = Patch::from_json(&invoicer_prefs::SCHEMA, members)
            .map_err(|error| write_error(error.to_string()))?;
        let ctx = invoicer_prefs::global_context(&self.session, self.global_file());
        ui_prefs::apply(&ctx, &patch)
            .map(drop)
            .map_err(|error| write_error(error.to_string()))
    }

    /// `time` (members of `[time]`) saved for `open`'s books, as the Invoicer
    /// saves them: the pins and slot 0 to these books' own table.
    fn save_books(&self, open: &Open, time: &Value) -> Result<(), TimerError> {
        let patch = Patch::from_json(&invoicer_prefs::SCHEMA, &json!({ "time": time }))
            .map_err(|error| write_error(error.to_string()))?;
        let ctx = invoicer_prefs::books_context(
            &self.session,
            self.global_file(),
            &open.vault,
            &open.main,
        );
        ui_prefs::apply(&ctx, &patch)
            .map(drop)
            .map_err(|error| write_error(error.to_string()))
    }

    /// The person, step, pins and slot 0 for `open`'s books.
    fn time_prefs(&self, open: &Open) -> TimePrefs {
        let ctx = invoicer_prefs::books_context(
            &self.session,
            self.global_file(),
            &open.vault,
            &open.main,
        );
        TimePrefs::from_prefs(ui_prefs::current(&ctx).prefs())
    }

    /// The chosen books, opened.
    fn chosen(&self) -> Result<Open, TimerError> {
        let books = self.settings().books.ok_or(TimerError::NoBooks)?;
        open_books(&books).map_err(|message| TimerError::Books { message })
    }

    /// The tracker at `now`.
    fn snapshot(&self, now: &NaiveDateTime) -> Snapshot {
        let global = self.global_prefs();
        let prefs = TimePrefs::from_prefs(&global);
        let Some(books) = settings_of(&global).books else {
            return Snapshot::unusable(None, "No books chosen".to_string(), &prefs);
        };
        match open_books(&books) {
            Ok(open) => {
                let prefs = self.time_prefs(&open);
                self.snapshot_of(&open, &prefs, now)
            }
            Err(problem) => Snapshot::unusable(Some(books), problem, &prefs),
        }
    }

    /// The tracker in `open`'s books for `prefs` at `now`.
    fn snapshot_of(&self, open: &Open, prefs: &TimePrefs, now: &NaiveDateTime) -> Snapshot {
        let shows = shows::RunningShows::from_prefs(&self.global_prefs());
        let moment = moment_of(now);
        let book = match open.time.load() {
            Ok(book) => book,
            Err(error) => {
                return Snapshot::unusable(Some(open.path.clone()), sentence(&error), prefs);
            }
        };
        let tracking = Tracking {
            books: &open.time,
            book: book.as_ref(),
            prefs,
            stops: &self.stops,
        };
        let state = match tracking.state(&moment) {
            Ok(state) => state,
            Err(error) => {
                return Snapshot::unusable(Some(open.path.clone()), sentence(&error), prefs);
            }
        };
        let banked: BTreeMap<String, i64> = book
            .as_ref()
            .map(|book| {
                track::day_totals(book, prefs.person.as_deref(), &moment.date)
                    .by_account
                    .into_iter()
                    .map(|(account, quantity)| (account.to_string(), seconds_of(quantity)))
                    .collect()
            })
            .unwrap_or_default();
        Snapshot::of(open, &state, banked, shows, epoch_of(now))
    }

    /// Remember `snapshot` as what this `TimerCore` last saw.
    fn saw(&self, snapshot: &Snapshot) {
        *lock(&self.seen) = Some(snapshot.seen());
    }

    /// The watcher's look: the state now, and what changed since the last
    /// look (or write), when anything did.
    fn look(&self) -> Option<(Option<TimerChange>, TimerState)> {
        let _writing = lock(&self.writes);
        let snapshot = self.snapshot(&(self.clock)());
        let previous = lock(&self.seen).replace(snapshot.seen());
        match previous {
            Some(previous) if previous.settled == snapshot.settled => None,
            previous => {
                let change =
                    previous.and_then(|previous| running_change(previous.run.as_ref(), &snapshot));
                Some((change, snapshot.state))
            }
        }
    }

    /// The account picker's list for `query`.
    fn accounts(&self, query: &str) -> Vec<TimerAccount> {
        let Ok(open) = self.chosen() else {
            return Vec::new();
        };
        let Ok(Some(book)) = open.time.load() else {
            return Vec::new();
        };
        let prefs = self.time_prefs(&open);
        let slots = track::slot_accounts(&book, &prefs);
        let current = slots
            .iter()
            .find(|(key, _, _)| *key == 0)
            .and_then(|(_, _, account)| account.as_deref());
        let recents: Vec<&str> = slots
            .iter()
            .filter(|(_, kind, _)| *kind == SlotKind::Recent)
            .filter_map(|(_, _, account)| account.as_deref())
            .collect();
        let names: Vec<&str> = book
            .accounts
            .values()
            .filter(|account| !account.is_archived())
            .map(|account| account.name.as_str())
            .collect();
        accounts::picker(query, &names, &recents, current)
            .into_iter()
            .map(|account| TimerAccount {
                label: track::label(&book, account),
                account: account.to_string(),
            })
            .collect()
    }
}

/// The tracker at one moment: what the menu shows, and what the watcher
/// compares.
struct Snapshot {
    state: TimerState,
    /// [`TimerState`] without the clock's figures.
    settled: Settled,
    /// My running timer.
    run: Option<Run>,
    /// My banked seconds today per account.
    banked: BTreeMap<String, i64>,
    /// My banked seconds today.
    day_banked: i64,
    shows: shows::RunningShows,
    /// How long the running stretch has run, in seconds with their fraction.
    stretch: Option<f64>,
}

/// What the watcher compares: the state without what the clock moves.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Settled {
    books: Option<String>,
    books_name: Option<String>,
    configured: bool,
    problem: Option<String>,
    person: Option<String>,
    step: i64,
    slots: Vec<SettledSlot>,
    /// Account, since, slot, note.
    running: Option<(String, String, Option<u8>, Option<String>)>,
    day_banked: i64,
}

/// A slot without its live figure.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SettledSlot {
    key: u8,
    kind: TimerSlotKind,
    account: Option<String>,
    label: Option<String>,
    /// My banked seconds on it today.
    banked: i64,
    running: bool,
}

/// My running timer, as far as a change is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    account: String,
    label: String,
    slot: Option<u8>,
    /// `HH:MM`.
    since: String,
    /// Its account's banked seconds today, before it stops.
    banked: i64,
}

/// What a `TimerCore` last saw.
#[derive(Debug, Clone)]
struct Seen {
    settled: Settled,
    run: Option<Run>,
}

impl Snapshot {
    /// Books that can't be used (or none chosen).
    fn unusable(books: Option<String>, problem: String, prefs: &TimePrefs) -> Self {
        let state = TimerState {
            books,
            books_name: None,
            configured: false,
            problem: Some(problem),
            person: prefs.person.clone(),
            step: prefs.step,
            slots: Vec::new(),
            running: None,
            today_minutes: 0,
        };
        Self {
            settled: Settled::of(&state, &[], 0),
            state,
            run: None,
            banked: BTreeMap::new(),
            day_banked: 0,
            shows: shows::RunningShows::default(),
            stretch: None,
        }
    }

    /// From the tracker's `state`, at `now` (epoch seconds, local).
    fn of(
        open: &Open,
        state: &TrackState,
        banked: BTreeMap<String, i64>,
        shows: shows::RunningShows,
        now: f64,
    ) -> Self {
        let stretch = state.running.as_ref().map(|running| {
            #[allow(clippy::cast_precision_loss, reason = "epoch seconds fit an f64")]
            let since =
                parse_moment(&running.since).map_or(now, |since| since.epoch_seconds() as f64);
            now - since
        });
        #[allow(
            clippy::cast_possible_truncation,
            reason = "a stretch's seconds fit an i64"
        )]
        let figures = stretch.map(|seconds| {
            let running = state
                .running
                .as_ref()
                .map_or(0, |running| running.banked_today.seconds);
            Figures::of(running, state.banked_today.seconds, seconds.floor() as i64)
        });
        let session = figures.map_or(0, |figures| figures.session);
        let slots: Vec<TimerSlot> = state
            .slots
            .iter()
            .map(|slot| TimerSlot {
                key: slot.key,
                kind: slot.kind.into(),
                account: slot.account.clone(),
                label: slot.label.clone(),
                today_minutes: shows::banked_minutes(slot.today.seconds)
                    + if slot.running { session } else { 0 },
                running: slot.running,
            })
            .collect();
        let running = state.running.as_ref().map(|running| TimerRunning {
            account: running.account.clone(),
            label: running.label.clone(),
            slot: running.slot,
            since: clock_of(&running.since),
            session_minutes: session,
            shown_minutes: figures.map_or(0, |figures| figures.shown(shows)),
            note: running.note.clone(),
        });
        let run = state.running.as_ref().map(|running| Run {
            account: running.account.clone(),
            label: running.label.clone(),
            slot: running.slot,
            since: clock_of(&running.since),
            banked: running.banked_today.seconds,
        });
        let day_banked = state.banked_today.seconds;
        let timer = TimerState {
            books: Some(open.path.clone()),
            books_name: books_name(Path::new(&open.path)),
            configured: state.configured,
            problem: None,
            person: state.person.clone(),
            step: state.step,
            slots,
            running,
            today_minutes: figures.map_or_else(|| shows::banked_minutes(day_banked), |f| f.day),
        };
        let banked_slots: Vec<i64> = state.slots.iter().map(|slot| slot.today.seconds).collect();
        Self {
            settled: Settled::of(&timer, &banked_slots, day_banked),
            state: timer,
            run,
            banked,
            day_banked,
            shows,
            stretch,
        }
    }

    fn seen(&self) -> Seen {
        Seen {
            settled: self.settled.clone(),
            run: self.run.clone(),
        }
    }
}

impl Settled {
    /// `state` without its live figures; `banked` is each slot's banked
    /// seconds, in order.
    fn of(state: &TimerState, banked: &[i64], day_banked: i64) -> Self {
        Self {
            books: state.books.clone(),
            books_name: state.books_name.clone(),
            configured: state.configured,
            problem: state.problem.clone(),
            person: state.person.clone(),
            step: state.step,
            slots: state
                .slots
                .iter()
                .zip(banked)
                .map(|(slot, banked)| SettledSlot {
                    key: slot.key,
                    kind: slot.kind,
                    account: slot.account.clone(),
                    label: slot.label.clone(),
                    banked: *banked,
                    running: slot.running,
                })
                .collect(),
            running: state.running.as_ref().map(|running| {
                (
                    running.account.clone(),
                    running.since.clone(),
                    running.slot,
                    running.note.clone(),
                )
            }),
            day_banked,
        }
    }
}

impl TimerChange {
    fn nothing() -> Self {
        Self {
            kind: TimerChangeKind::Nothing,
            started: None,
            stopped: None,
            stopped_minutes: None,
            slot: None,
            text: NO_TIMER.to_string(),
        }
    }
}

/// What a write did, from my running timer `before` to `after`.
fn change_of(action: &Action, before: Option<&Run>, after: &Snapshot) -> TimerChange {
    if let Some(change) = running_change(before, after) {
        return change;
    }
    match (action, after.run.as_ref()) {
        (Action::Adjust(minutes), Some(run)) => {
            let sign = if *minutes < 0 { '−' } else { '+' };
            TimerChange {
                kind: TimerChangeKind::Adjusted,
                started: None,
                stopped: None,
                stopped_minutes: None,
                slot: run.slot,
                text: format!("{} {sign}{}", run.label, shows::minutes_text(minutes.abs())),
            }
        }
        (Action::Snap, Some(run)) => TimerChange {
            kind: TimerChangeKind::Snapped,
            started: None,
            stopped: None,
            stopped_minutes: None,
            slot: run.slot,
            text: format!("{} since {}", run.label, run.since),
        },
        _ => TimerChange::nothing(),
    }
}

/// What changed in what's running, from `before` to `after`'s: started,
/// stopped or switched; `None` when the same account runs (or none).
fn running_change(before: Option<&Run>, after: &Snapshot) -> Option<TimerChange> {
    let came_to = |stopped: &Run| {
        shows::stopped_minutes(
            after.shows,
            stopped.banked,
            after.banked.get(&stopped.account).copied().unwrap_or(0),
            after.day_banked,
        )
    };
    match (before, after.run.as_ref()) {
        (None, None) => None,
        (None, Some(started)) => Some(TimerChange {
            kind: TimerChangeKind::Started,
            started: Some(started.label.clone()),
            stopped: None,
            stopped_minutes: None,
            slot: started.slot,
            text: match started.slot {
                Some(slot) => format!("▶ Started {} ({slot})", started.label),
                None => format!("▶ Started {}", started.label),
            },
        }),
        (Some(stopped), None) => {
            let minutes = came_to(stopped);
            Some(TimerChange {
                kind: TimerChangeKind::Stopped,
                started: None,
                stopped: Some(stopped.label.clone()),
                stopped_minutes: Some(minutes),
                slot: stopped.slot,
                text: format!(
                    "■ Stopped {} · {}",
                    stopped.label,
                    shows::minutes_text(minutes)
                ),
            })
        }
        (Some(stopped), Some(started)) if stopped.account != started.account => {
            let minutes = came_to(stopped);
            Some(TimerChange {
                kind: TimerChangeKind::Switched,
                started: Some(started.label.clone()),
                stopped: Some(stopped.label.clone()),
                stopped_minutes: Some(minutes),
                slot: started.slot,
                text: format!(
                    "⇄ {} ({} {})",
                    started.label,
                    stopped.label,
                    shows::minutes_text(minutes)
                ),
            })
        }
        (Some(_), Some(_)) => None,
    }
}

/// The settings in the effective preferences' wire object.
fn settings_of(prefs: &Value) -> TimerSettings {
    let timer = &prefs["timer"];
    let text = |key: &str| {
        timer[key]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    TimerSettings {
        books: text("books"),
        hotkey: text("hotkey").unwrap_or_else(|| TIMER_HOTKEY_DEFAULT.to_string()),
        direct_keys: timer["direct-keys"].as_bool().unwrap_or(false),
        toast: timer["toast"].as_bool().unwrap_or(true),
        running_shows: shows::RunningShows::from_prefs(prefs).into(),
    }
}

/// The books whose main journal is `path`, or why not, in plain words.
fn open_books(path: &str) -> Result<Open, String> {
    let file = Path::new(path);
    if !file.is_file() {
        return Err(format!("The books file {path} isn't there"));
    }
    let (vault, main) = LocalVault::for_journal(file)
        .map_err(|error| format!("The books at {path} can't be opened: {error}"))?;
    let vault: Arc<dyn Vault> = Arc::new(vault);
    let time = TimeBooks::open(Arc::clone(&vault), main.clone())
        .map_err(|error| format!("The books at {path} can't be read: {error}"))?;
    Ok(Open {
        path: path.to_string(),
        time,
        vault,
        main,
    })
}

/// The books' short name, as the Invoicer titles its window: the main
/// journal's leading comment when it reads as a title, else its folder's
/// name, else the file's. Only the comment lines at the top are read.
fn books_name(main: &Path) -> Option<String> {
    const HEAD: u64 = 16 * 1024;
    let mut head = Vec::new();
    std::fs::File::open(main)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut head)
        .ok()?;
    let head = String::from_utf8_lossy(&head);
    let comments: String = head
        .lines()
        .take_while(|line| {
            let line = line.trim_start();
            line.is_empty() || line.starts_with([';', '#', '*'])
        })
        .flat_map(|line| [line, "\n"])
        .collect();
    ledgeline_core::parse::parse_journal(&comments, &main.to_string_lossy())
        .ok()
        .as_ref()
        .and_then(ledgeline_core::title::journal_title)
        .or_else(|| {
            main.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
}

/// `now` as the time files write it.
fn moment_of(now: &NaiveDateTime) -> Moment {
    Moment::new(
        now.date().format("%Y-%m-%d").to_string(),
        now.num_seconds_from_midnight(),
    )
}

/// `now` in local epoch seconds (as [`Moment::epoch_seconds`] counts them),
/// with the fraction.
fn epoch_of(now: &NaiveDateTime) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "epoch seconds fit an f64")]
    let whole = moment_of(now).epoch_seconds() as f64;
    whole + f64::from(now.nanosecond().min(999_999_999)) / 1e9
}

/// `HH:MM` of a `YYYY-MM-DDTHH:MM:SS` timestamp.
fn clock_of(timestamp: &str) -> String {
    timestamp.get(11..16).unwrap_or(timestamp).to_string()
}

/// Seconds until a stretch `stretch` seconds long reaches its next whole
/// minute (a start moved into the future reads `0m` until a minute after
/// it).
fn seconds_to_next_minute(stretch: f64) -> f64 {
    if stretch < 0.0 {
        60.0 - stretch
    } else {
        60.0 - stretch.rem_euclid(60.0)
    }
}

/// A tracker error as the Timer answers it.
fn timer_error(error: TimeOpError) -> TimerError {
    match error {
        TimeOpError::NotSetUp(_) => TimerError::NotSetUp,
        TimeOpError::SlotEmpty(slot) => TimerError::SlotEmpty { slot },
        TimeOpError::Note {
            message,
            suggestion: Some(suggestion),
            ..
        } => write_error(format!("{message} (for example: {suggestion:?})")),
        other => write_error(other.to_string()),
    }
}

fn write_error(message: String) -> TimerError {
    TimerError::Write {
        message: sentence(&message),
    }
}

/// `text` with a capital first letter, as a sentence on its own.
fn sentence(text: &impl ToString) -> String {
    let text = text.to_string();
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A lock, poisoned or not (every guarded value is replaced whole).
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
