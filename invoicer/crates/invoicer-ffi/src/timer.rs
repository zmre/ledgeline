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
//!   so the menu bar and the Invoicer agree; and their text (`0m`, `12m`,
//!   `1h 05m`), written here, so the Timer writes none of its own.
//! - **One read per refresh**: [`TimerCore::state`] is the menu bar's text,
//!   the panel and when to ask again, from one look at the clock and the
//!   files, so the title and the panel never disagree. Every write answers
//!   the state after it ([`TimerOutcome`]).
//! - **Watching**: [`TimerCore::watch`] runs its own watcher on the books'
//!   folder and `ui-prefs.toml` and reports what changed since this
//!   `TimerCore` last looked; its own writes update what it last saw, so they
//!   are never reported back.
//!
//! The UniFFI exports are Apple targets only, as the rest of the crate's.

mod accounts;
mod cache;
mod watch;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{NaiveDateTime, Timelike as _};
use invoicer_core::prefs::{self as invoicer_prefs, TIMER_HOTKEY_DEFAULT};
use invoicer_core::time::last_stop::LastStops;
use invoicer_core::time::shows::{self, Banked, Figures};
use invoicer_core::time::track::{self, SlotKind, TrackState};
use invoicer_core::time::tracking::{Target, Tracked, Tracking};
use invoicer_core::time::{TimeBooks, TimeOpError, TimePrefs, moment_at, parse_moment};
use ledgeline_core::time::model::TimeBook;
use ledgeline_core::ui_prefs::{self as ui_prefs, Patch, UiPrefsSession};
use ledgeline_core::vault::{LocalVault, Vault};
use ledgeline_shell::AppDirs;
use serde_json::{Value, json};

use cache::{Cache, Stamps};
use watch::Watch;

/// What the log lines start with.
const LOG_PREFIX: &str = "ledgeline-timer";

/// What [`TimerChange::text`] says when nothing runs.
const NO_TIMER: &str = "No active timer";

/// The pins: slots 1 to this.
const PINS: u8 = 5;

/// How soon to look again, in seconds, while the books can't be used: a
/// volume not mounted yet, a folder still syncing.
const RECHECK_SECONDS: f64 = 30.0;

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

/// What a running timer's figure counts: the tracker's own
/// [`shows::RunningShows`], as Swift sees it.
pub use invoicer_core::time::shows::RunningShows;

#[cfg(target_vendor = "apple")]
#[uniffi::remote(Enum)]
pub enum RunningShows {
    /// The running account's time today (the default).
    Account,
    /// Everything tracked today.
    Day,
    /// Only this stretch.
    Session,
}

/// The tracker as the menu shows it, at one moment.
#[derive(Debug, Clone, PartialEq)]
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
    /// [`Self::today_minutes`] as a running timer reads: `0m`, `1h 05m`.
    pub today_text: String,
    /// The menu bar's text: the running timer's figure as
    /// `time.running-shows` counts it ([`TimerRunning::shown_text`]). `None`
    /// when nothing runs.
    pub title: Option<String>,
    /// When to call [`TimerCore::state`] again, in seconds: when the running
    /// stretch reaches its next minute; about 30 s while [`Self::problem`]
    /// says the books can't be used (they may be on a volume not mounted
    /// yet); `None` when nothing will change until the files do (the
    /// watcher says so).
    pub refresh_in_seconds: Option<f64>,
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
    /// [`Self::today_minutes`] as text: `0m`, `1h 05m`.
    pub today_text: String,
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
    /// The figure `time.running-shows` counts.
    pub shown_minutes: i64,
    /// [`Self::shown_minutes`] as text: the menu bar's
    /// ([`TimerState::title`]).
    pub shown_text: String,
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

/// A write's answer: what it did, and the tracker after it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct TimerOutcome {
    /// What it did: the toast.
    pub change: TimerChange,
    /// The tracker after it, as [`TimerCore::state`] would answer.
    pub state: TimerState,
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

/// Why a call was refused. Flat across the FFI: each case carries its
/// text (`message`, the `Display` below), which the Timer shows as it is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Error), uniffi(flat_error))]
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
    /// `change` is `Some` when what's running in the same books changed
    /// (started, stopped, switched); the Timer toasts it. `None` when only
    /// the rest changed: the slots, the totals, the settings (`[timer]`,
    /// `time.running-shows`: read [`TimerCore::settings`] again), or other
    /// books altogether. `state` is the new state.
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
        let running_shows = settings.running_shows;
        shared.save_global(&json!({
            "timer": {
                "books": books,
                "hotkey": settings.hotkey.trim(),
                "direct-keys": settings.direct_keys,
                "toast": settings.toast,
            },
            "time": { "running-shows": running_shows.name() },
        }))?;
        self.own_write_now();
        if moved && let Some(watch) = lock(&self.watch).as_ref() {
            watch.repoint();
        }
        Ok(())
    }

    /// The tracker now: the menu bar's text, the panel, and when to ask
    /// again ([`TimerState::refresh_in_seconds`]), from one read of the clock
    /// and the files.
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
    pub fn toggle_slot(&self, slot: u8) -> Result<TimerOutcome, TimerError> {
        self.act(Action::Toggle(Target::Slot(slot)))
    }

    /// Other…: toggle `account`; remembered as slot 0 when no slot 1–9 holds
    /// it.
    ///
    /// # Errors
    /// As [`Self::toggle_slot`].
    pub fn toggle_account(&self, account: String) -> Result<TimerOutcome, TimerError> {
        self.act(Action::Toggle(Target::Account(account)))
    }

    /// Stop the running timer, banking its time. Nothing runs: a
    /// [`TimerChangeKind::Nothing`] change.
    ///
    /// # Errors
    /// As [`Self::toggle_slot`].
    pub fn stop(&self) -> Result<TimerOutcome, TimerError> {
        self.act(Action::Stop)
    }

    /// Signed minutes on the running account (the panel's `+`/`−` pass
    /// ±step): its start moves back (or on). Nothing runs: a
    /// [`TimerChangeKind::Nothing`] change.
    ///
    /// # Errors
    /// As [`Self::toggle_slot`].
    pub fn adjust(&self, minutes: i64) -> Result<TimerOutcome, TimerError> {
        self.act(Action::Adjust(minutes))
    }

    /// Start where the last entry ended (the Invoicer's `_`): the last stop
    /// on this machine, the same day, else (timeclock) the end of my latest
    /// session.
    ///
    /// # Errors
    /// [`TimerError::Write`] when no earlier end is known; as
    /// [`Self::toggle_slot`].
    pub fn snap(&self) -> Result<TimerOutcome, TimerError> {
        self.act(Action::Snap)
    }

    /// Set the running entry's note (today's note on its line), only while
    /// `account` is the one running: a panel opened on a timer another app
    /// has since stopped can't note it. Answers the state after.
    ///
    /// # Errors
    /// [`TimerError::Write`] when `account` is no longer running, or the
    /// note can't be written as it is (a `tag:` hledger would read, with a
    /// suggestion); as [`Self::toggle_slot`].
    pub fn set_note(&self, account: String, note: String) -> Result<TimerState, TimerError> {
        self.act(Action::Note { account, note })
            .map(|outcome| outcome.state)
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
        let open = shared.chosen(&shared.settings())?;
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
        self.own_write_now();
        Ok(())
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
                opened: Cache::default(),
                candidates: Cache::default(),
                #[cfg(test)]
                meanwhile: Mutex::new(None),
                #[cfg(test)]
                after_write: Mutex::new(None),
            }),
            watch: Mutex::new(None),
        })
    }

    /// One tracker write, all under the tracker's machine-wide write lock:
    /// the state it starts from, the write (for whatever runs then, not
    /// what ran when this core last looked), and the state it leaves. What
    /// it did comes from the write's own outcome.
    fn act(&self, action: Action) -> Result<TimerOutcome, TimerError> {
        let shared = &self.shared;
        let _writing = lock(&shared.writes);
        let now = (shared.clock)();
        let moment = moment_at(&now);
        let settings = shared.settings();
        let open = shared.chosen(&settings)?;
        let prefs = shared.time_prefs(&open);
        #[cfg(test)]
        if let Some(meanwhile) = lock(&shared.meanwhile).take() {
            meanwhile();
        }
        let tracking = Tracking {
            books: &open.time,
            book: None,
            prefs: &prefs,
            stops: &shared.stops,
        };
        let (before, missed, done, after) = tracking
            .exclusive(|locked| {
                let book = Some(locked.book());
                let before = shared.snapshot_in(&open, &prefs, &settings, book, &now);
                let missed = shared.missed(&before, book);
                let done = match (&action, before.run.as_ref()) {
                    (Action::Toggle(target), _) => {
                        Done::Tracked(Box::new(locked.toggle(target, &moment)?))
                    }
                    (Action::Note { account, note }, _) => {
                        locked.note_running(account, &moment.date, note)?;
                        Done::Noted
                    }
                    (Action::Stop | Action::Adjust(_) | Action::Snap, None) => Done::Nothing,
                    (Action::Stop, Some(_)) => {
                        Done::Tracked(Box::new(locked.stop(&moment, false)?))
                    }
                    (Action::Adjust(minutes), Some(_)) => {
                        Done::Tracked(Box::new(locked.adjust_running(Some(*minutes), &moment)?))
                    }
                    (Action::Snap, Some(_)) => Done::Tracked(Box::new(locked.snap(None, &moment)?)),
                };
                // What the write left, read before another app can write. A
                // failed read fails nothing: the write is done.
                let after = match done {
                    Done::Nothing => None,
                    Done::Tracked(_) | Done::Noted => {
                        #[cfg(test)]
                        if let Some(after_write) = lock(&shared.after_write).take() {
                            after_write();
                        }
                        Some(open.time.load())
                    }
                };
                Ok((before, missed, done, after))
            })
            .map_err(timer_error)?;
        let Some(reread) = after else {
            self.own_write(missed, &before);
            return Ok(TimerOutcome {
                change: TimerChange::nothing(),
                state: before.state,
            });
        };
        let prefs = match &done {
            Done::Tracked(tracked) => {
                tracked.log_warnings(LOG_PREFIX);
                match &tracked.remember_other {
                    Some(account) => {
                        if let Err(error) = shared.save_books(&open, &json!({ "other": account })) {
                            eprintln!("{LOG_PREFIX}: slot 0 wasn't saved: {error}");
                        }
                        shared.time_prefs(&open)
                    }
                    None => prefs,
                }
            }
            Done::Nothing | Done::Noted => prefs,
        };
        let book = match reread {
            Ok(book) => book,
            Err(error) => {
                // Not [`Self::own_write`]: the watcher's next look reads what
                // the write left, and tells it.
                eprintln!("{LOG_PREFIX}: the time files couldn't be read after a write: {error}");
                let problem = sentence(&error);
                return Ok(TimerOutcome {
                    change: TimerChange::saved_unread(&problem),
                    state: Snapshot::unusable(&settings, problem, &prefs).state,
                });
            }
        };
        let after = shared.snapshot_in(&open, &prefs, &settings, book.as_ref(), &now);
        self.own_write(missed, &after);
        Ok(TimerOutcome {
            change: change_of(&done, &before, &after, book.as_ref()),
            state: after.state,
        })
    }

    /// [`Self::own_write`] after a write that leaves the time files alone (a
    /// pin, the settings): the state now is what it left.
    fn own_write_now(&self) {
        let shared = &self.shared;
        let read = shared.read(&(shared.clock)());
        let missed = shared.missed(&read.snapshot, read.book.as_ref());
        self.own_write(missed, &read.snapshot);
    }

    /// This core's own write left `after`: remember it as seen, so the
    /// watcher never reports the write back. `missed`, a start or stop made
    /// elsewhere that the watcher hadn't reported yet (between its last look
    /// and the write: [`Shared::missed`] on the state the write started
    /// from), would be hidden by that, so it is told to the listener now.
    fn own_write(&self, missed: Option<TimerChange>, after: &Snapshot) {
        self.shared.saw(after);
        self.shared.candidates.clear();
        if let Some(change) = missed
            && let Some(watch) = lock(&self.watch).as_ref()
        {
            watch.tell(change, after.state.clone());
        }
    }
}

/// A tracker write.
#[derive(Debug)]
enum Action {
    Toggle(Target),
    Stop,
    Adjust(i64),
    Snap,
    /// The note, on `account` while it runs.
    Note {
        account: String,
        note: String,
    },
}

/// What a write did.
enum Done {
    /// Started, stopped, moved.
    Tracked(Box<Tracked>),
    /// The note.
    Noted,
    /// Nothing: nothing was running.
    Nothing,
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
    /// The books last opened ([`Self::opened`]).
    opened: Cache<Open>,
    /// The account picker's candidates ([`Self::candidates`]).
    candidates: Cache<Candidates>,
    /// Another app's write, made once by the next tracker write after it
    /// has read its settings and before it takes the tracker's lock: the
    /// race the lock must win.
    #[cfg(test)]
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Run once by the next tracker write, after it has written and before
    /// it reads back what it left.
    #[cfg(test)]
    after_write: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// The open books.
struct Open {
    /// The main journal as chosen.
    path: String,
    time: TimeBooks,
    /// The books' short name ([`books_name`]).
    name: Option<String>,
}

/// The account picker's candidates in one set of books: every account not
/// archived, in the book's order, the recents (slots 6–9) and slot 0's.
struct Candidates {
    names: Vec<String>,
    recents: Vec<String>,
    current: Option<String>,
    /// Each one's label, for people ([`track::label`]).
    labels: BTreeMap<String, String>,
}

/// One read of the tracker: the state, the books (when they opened) and the
/// book (when it parsed).
struct Read {
    snapshot: Snapshot,
    open: Option<Arc<Open>>,
    book: Option<TimeBook>,
}

impl Read {
    /// The folders the roll-up and every time file are in, canonical: the
    /// watcher watches those outside the books' folder (a time folder
    /// symlinked elsewhere).
    fn folders(&self) -> BTreeSet<PathBuf> {
        let Some(open) = &self.open else {
            return BTreeSet::new();
        };
        let vault = open.time.vault();
        let sources = self
            .book
            .iter()
            .flat_map(|book| book.sources.iter().map(|source| &source.path));
        std::iter::once(&open.time.paths.rollup)
            .chain(sources)
            .filter_map(|path| vault.local_path(path))
            .filter_map(|file| file.parent().map(Path::to_path_buf))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|dir| dunce::canonicalize(dir).ok())
            .collect()
    }
}

/// What the watcher's look found.
struct Look {
    /// The state, and the start or stop, when anything differs from what
    /// was last seen.
    report: Option<(Option<TimerChange>, TimerState)>,
    /// [`Read::folders`].
    folders: BTreeSet<PathBuf>,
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
            open.time.vault(),
            open.time.main(),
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
            open.time.vault(),
            open.time.main(),
        );
        TimePrefs::from_prefs(ui_prefs::current(&ctx).prefs())
    }

    /// The books `settings` chose, opened.
    fn chosen(&self, settings: &TimerSettings) -> Result<Arc<Open>, TimerError> {
        let books = settings.books.as_deref().ok_or(TimerError::NoBooks)?;
        self.opened(books)
            .map_err(|message| TimerError::Books { message })
    }

    /// The books whose main journal is `path`, opened, or why not in plain
    /// words: as last opened while neither file opening reads (the main
    /// journal, its `ledgeline.toml`) has changed.
    fn opened(&self, path: &str) -> Result<Arc<Open>, String> {
        self.opened.get_or_read(path, || {
            let main = Path::new(path);
            let settings = main.parent().map(|dir| dir.join(ui_prefs::LEDGER_FILE));
            let stamps = Stamps::of(std::iter::once(main.to_path_buf()).chain(settings));
            open_books(path).map(|open| (open, stamps))
        })
    }

    /// The tracker at `now`.
    fn snapshot(&self, now: &NaiveDateTime) -> Snapshot {
        self.read(now).snapshot
    }

    /// The tracker at `now`, with the books and the book it was read from.
    fn read(&self, now: &NaiveDateTime) -> Read {
        let global = self.global_prefs();
        let prefs = TimePrefs::from_prefs(&global);
        let settings = settings_of(&global);
        let unusable = |problem: String, open: Option<Arc<Open>>| Read {
            snapshot: Snapshot::unusable(&settings, problem, &prefs),
            open,
            book: None,
        };
        let Some(books) = settings.books.clone() else {
            return unusable("No books chosen".to_string(), None);
        };
        let open = match self.opened(&books) {
            Ok(open) => open,
            Err(problem) => return unusable(problem, None),
        };
        let prefs = self.time_prefs(&open);
        match open.time.load() {
            Ok(book) => Read {
                snapshot: self.snapshot_in(&open, &prefs, &settings, book.as_ref(), now),
                open: Some(open),
                book,
            },
            Err(error) => Read {
                snapshot: Snapshot::unusable(&settings, sentence(&error), &prefs),
                open: Some(open),
                book: None,
            },
        }
    }

    /// The tracker in `open`'s books for `prefs` and `settings` at `now`,
    /// over `book` as read (`None` before setup).
    fn snapshot_in(
        &self,
        open: &Open,
        prefs: &TimePrefs,
        settings: &TimerSettings,
        book: Option<&TimeBook>,
        now: &NaiveDateTime,
    ) -> Snapshot {
        let moment = moment_at(now);
        let tracking = Tracking {
            books: &open.time,
            book,
            prefs,
            stops: &self.stops,
        };
        match tracking.state(&moment) {
            Ok(state) => Snapshot::of(open, &state, book, settings, epoch_of(now)),
            Err(error) => Snapshot::unusable(settings, sentence(&error), prefs),
        }
    }

    /// Remember `snapshot` as what this `TimerCore` last saw.
    fn saw(&self, snapshot: &Snapshot) {
        *lock(&self.seen) = Some(snapshot.seen());
    }

    /// The start or stop between what this `TimerCore` last saw and `now`
    /// (read from `book`), in the same usable books: what the watcher would
    /// report.
    fn missed(&self, now: &Snapshot, book: Option<&TimeBook>) -> Option<TimerChange> {
        lock(&self.seen)
            .as_ref()
            .filter(|seen| seen.settled.same_books(&now.settled))
            .and_then(|seen| running_change(seen.run.as_ref(), now, book))
    }

    /// The watcher's look: the state now, and what changed since the last
    /// look (or write), when anything did. A start or stop is reported only
    /// between two looks at the same usable books: books chosen anew, or
    /// found again (a volume mounted), are news, not a change.
    fn look(&self) -> Look {
        let _writing = lock(&self.writes);
        // Something changed on disk: read it all afresh.
        self.opened.clear();
        self.candidates.clear();
        let read = self.read(&(self.clock)());
        let change = self.missed(&read.snapshot, read.book.as_ref());
        let previous = lock(&self.seen).replace(read.snapshot.seen());
        let folders = read.folders();
        Look {
            report: match previous {
                Some(previous) if previous.settled == read.snapshot.settled => None,
                _ => Some((change, read.snapshot.state)),
            },
            folders,
        }
    }

    /// The account picker's list for `query`.
    fn accounts(&self, query: &str) -> Vec<TimerAccount> {
        let Some(candidates) = self.candidates() else {
            return Vec::new();
        };
        let names: Vec<&str> = candidates.names.iter().map(String::as_str).collect();
        let recents: Vec<&str> = candidates.recents.iter().map(String::as_str).collect();
        accounts::picker(query, &names, &recents, candidates.current.as_deref())
            .into_iter()
            .map(|account| TimerAccount {
                label: candidates
                    .labels
                    .get(account)
                    .cloned()
                    .unwrap_or_else(|| account.to_string()),
                account: account.to_string(),
            })
            .collect()
    }

    /// The account picker's candidates in the chosen books (`None` when
    /// they can't be used, or before setup): as last read while none of
    /// the files they come from has changed, so a key press reads none.
    fn candidates(&self) -> Option<Arc<Candidates>> {
        let open = self.chosen(&self.settings()).ok()?;
        self.candidates
            .get_or_read(&open.path, || {
                let book = open.time.load().ok().flatten().ok_or(())?;
                let prefs = self.time_prefs(&open);
                let slots = track::slot_accounts(&book, &prefs);
                let current = slots
                    .iter()
                    .find(|(key, _, _)| *key == 0)
                    .and_then(|(_, _, account)| account.clone());
                let recents: Vec<String> = slots
                    .iter()
                    .filter(|(_, kind, _)| *kind == SlotKind::Recent)
                    .filter_map(|(_, _, account)| account.clone())
                    .collect();
                let names: Vec<String> = book
                    .accounts
                    .values()
                    .filter(|account| !account.is_archived())
                    .map(|account| account.name.clone())
                    .collect();
                let labels = names
                    .iter()
                    .chain(&recents)
                    .chain(&current)
                    .map(|account| (account.clone(), track::label(&book, account)))
                    .collect();
                let stamps = Stamps::of(self.candidate_files(&open, &book));
                let candidates = Candidates {
                    names,
                    recents,
                    current,
                    labels,
                };
                Ok::<_, ()>((candidates, stamps))
            })
            .ok()
    }

    /// The files the picker's candidates come from: the time files, the
    /// roll-up and the accounts file, the books' `ledgeline.toml` and
    /// `ui-prefs.toml` (the pins, slot 0, the person).
    fn candidate_files(&self, open: &Open, book: &TimeBook) -> Vec<PathBuf> {
        let vault = open.time.vault();
        let paths = &open.time.paths;
        let journals = [&paths.rollup, &paths.accounts]
            .into_iter()
            .chain(book.sources.iter().map(|source| &source.path))
            .filter_map(|path| vault.local_path(path));
        let settings = Path::new(&open.path)
            .parent()
            .map(|dir| dir.join(ui_prefs::LEDGER_FILE));
        journals.chain(settings).chain(self.global_file()).collect()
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
    /// Who I am in the books.
    person: Option<String>,
    /// The date it's for: `YYYY-MM-DD`.
    today: String,
    /// My banked seconds today.
    day_banked: i64,
    shows: shows::RunningShows,
}

/// What the watcher compares: the state without what the clock moves, and
/// the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Settled {
    settings: TimerSettings,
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
    /// The day it began: `YYYY-MM-DD`.
    from: String,
    /// Its account's banked seconds per day from [`Self::from`] on, before
    /// it stops: a stop banks each day's part of the stretch on that day.
    banked: BTreeMap<String, i64>,
}

/// What a `TimerCore` last saw.
#[derive(Debug, Clone)]
struct Seen {
    settled: Settled,
    run: Option<Run>,
}

impl Snapshot {
    /// Books that can't be used (or none chosen), for `problem`.
    fn unusable(settings: &TimerSettings, problem: String, prefs: &TimePrefs) -> Self {
        let state = TimerState {
            books: settings.books.clone(),
            books_name: None,
            configured: false,
            problem: Some(problem),
            person: prefs.person.clone(),
            step: prefs.step,
            slots: Vec::new(),
            running: None,
            today_minutes: 0,
            today_text: shows::minutes_text(0),
            title: None,
            refresh_in_seconds: Some(RECHECK_SECONDS),
        };
        Self {
            settled: Settled::of(settings, &state, &[], 0),
            state,
            run: None,
            person: prefs.person.clone(),
            today: String::new(),
            day_banked: 0,
            shows: settings.running_shows,
        }
    }

    /// From the tracker's `state` over `book` for `settings`, at `now`
    /// (epoch seconds, local).
    fn of(
        open: &Open,
        state: &TrackState,
        book: Option<&TimeBook>,
        settings: &TimerSettings,
        now: f64,
    ) -> Self {
        let shows = settings.running_shows;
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
        let figures = stretch.and_then(|seconds| Figures::running(state, seconds.floor() as i64));
        let session = figures.map_or(0, |figures| figures.session);
        let slots: Vec<TimerSlot> = state
            .slots
            .iter()
            .map(|slot| {
                let minutes = shows::banked_minutes(slot.today.seconds)
                    + if slot.running { session } else { 0 };
                TimerSlot {
                    key: slot.key,
                    kind: slot.kind.into(),
                    account: slot.account.clone(),
                    label: slot.label.clone(),
                    today_minutes: minutes,
                    today_text: shows::minutes_text(minutes),
                    running: slot.running,
                }
            })
            .collect();
        let running = state.running.as_ref().map(|running| {
            let shown = figures.map_or(0, |figures| figures.shown(shows));
            TimerRunning {
                account: running.account.clone(),
                label: running.label.clone(),
                slot: running.slot,
                since: clock_of(&running.since),
                session_minutes: session,
                shown_minutes: shown,
                shown_text: shows::minutes_text(shown),
                note: running.note.clone(),
            }
        });
        let run = state.running.as_ref().map(|running| {
            let from = parse_moment(&running.since)
                .map_or_else(|| state.today.clone(), |since| since.date);
            Run {
                account: running.account.clone(),
                label: running.label.clone(),
                slot: running.slot,
                banked: banked_by_day(book, state.person.as_deref(), &running.account, &from),
                from,
            }
        });
        let day_banked = state.banked_today.seconds;
        let today = figures.map_or_else(|| shows::banked_minutes(day_banked), |f| f.day);
        let timer = TimerState {
            books: Some(open.path.clone()),
            books_name: open.name.clone(),
            configured: state.configured,
            problem: None,
            person: state.person.clone(),
            step: state.step,
            title: running.as_ref().map(|running| running.shown_text.clone()),
            slots,
            running,
            today_minutes: today,
            today_text: shows::minutes_text(today),
            refresh_in_seconds: stretch.map(seconds_to_next_minute),
        };
        let banked_slots: Vec<i64> = state.slots.iter().map(|slot| slot.today.seconds).collect();
        Self {
            settled: Settled::of(settings, &timer, &banked_slots, day_banked),
            state: timer,
            run,
            person: state.person.clone(),
            today: state.today.clone(),
            day_banked,
            shows,
        }
    }

    /// What `stopped` came to, as this look after the stop counts it:
    /// `banked` is what the stop banked.
    fn came_to(&self, stopped: &Run, banked: Banked, book: Option<&TimeBook>) -> i64 {
        let account_today =
            banked_by_day(book, self.person.as_deref(), &stopped.account, &self.today)
                .get(&self.today)
                .copied()
                .unwrap_or(0);
        shows::stopped_minutes(self.shows, banked, account_today, self.day_banked)
    }

    fn seen(&self) -> Seen {
        Seen {
            settled: self.settled.clone(),
            run: self.run.clone(),
        }
    }
}

impl Settled {
    /// `state` without its live figures, with `settings`; `banked` is each
    /// slot's banked seconds, in order.
    fn of(settings: &TimerSettings, state: &TimerState, banked: &[i64], day_banked: i64) -> Self {
        Self {
            settings: settings.clone(),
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

    /// Whether `self` and `other` are looks at the same books, both usable:
    /// what ran in one and runs in the other is then a start or a stop.
    fn same_books(&self, other: &Self) -> bool {
        self.books == other.books && self.problem.is_none() && other.problem.is_none()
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

    /// A write that was saved, though what it left couldn't be read back.
    fn saved_unread(problem: &str) -> Self {
        Self {
            text: format!("Saved, but the time files couldn't be read back. {problem}"),
            ..Self::nothing()
        }
    }

    fn started(started: &Run) -> Self {
        Self {
            kind: TimerChangeKind::Started,
            started: Some(started.label.clone()),
            stopped: None,
            stopped_minutes: None,
            slot: started.slot,
            text: match started.slot {
                Some(slot) => format!("▶ Started {} ({slot})", started.label),
                None => format!("▶ Started {}", started.label),
            },
        }
    }

    /// `stopped`, which came to `minutes`.
    fn stopped(stopped: &Run, minutes: i64) -> Self {
        Self {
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
        }
    }

    /// `stopped`, which came to `minutes`, then `started`.
    fn switched(stopped: &Run, minutes: i64, started: &Run) -> Self {
        Self {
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
        }
    }

    /// `run`'s start moved back by `minutes` (on, when negative). None: it
    /// was under a minute old, and the start is now.
    fn adjusted(run: &Run, minutes: i64) -> Self {
        let sign = if minutes < 0 { '−' } else { '+' };
        let text = if minutes == 0 {
            format!("{} started just now", run.label)
        } else {
            format!("{} {sign}{}", run.label, shows::minutes_text(minutes.abs()))
        };
        Self {
            kind: TimerChangeKind::Adjusted,
            started: None,
            stopped: None,
            stopped_minutes: None,
            slot: run.slot,
            text,
        }
    }

    /// `run`'s start moved back to `since` (`HH:MM`).
    fn snapped(run: &Run, since: &str) -> Self {
        Self {
            kind: TimerChangeKind::Snapped,
            started: None,
            stopped: None,
            stopped_minutes: None,
            slot: run.slot,
            text: format!("{} since {since}", run.label),
        }
    }
}

/// What a write did, from its own outcome: the timer it stopped was the
/// one running in `before` (read under the same lock), the one it started
/// runs in `after`, read from `book`.
fn change_of(
    done: &Done,
    before: &Snapshot,
    after: &Snapshot,
    book: Option<&TimeBook>,
) -> TimerChange {
    let Done::Tracked(tracked) = done else {
        return TimerChange::nothing();
    };
    let outcome = &tracked.written.done;
    let stopped = outcome.stopped.as_ref().and_then(|stopped| {
        let banked = Banked::of_days(
            stopped
                .days
                .iter()
                .map(|(date, minutes)| (date.as_str(), minutes * 60)),
            &after.today,
        );
        before
            .run
            .as_ref()
            .filter(|run| run.account == stopped.account)
            .map(|run| (run, after.came_to(run, banked, book)))
    });
    let started = outcome
        .started
        .as_deref()
        .and_then(|account| after.run.as_ref().filter(|run| run.account == account));
    match (stopped, started) {
        (Some((stopped, minutes)), Some(started)) => {
            TimerChange::switched(stopped, minutes, started)
        }
        (Some((stopped, minutes)), None) => TimerChange::stopped(stopped, minutes),
        (None, Some(started)) => TimerChange::started(started),
        (None, None) => match (after.run.as_ref(), outcome.applied, &outcome.since) {
            (Some(run), Some(minutes), _) => TimerChange::adjusted(run, minutes),
            (Some(run), None, Some(since)) => TimerChange::snapped(run, &clock_of(since)),
            _ => TimerChange::nothing(),
        },
    }
}

/// What changed in what's running, from `before` to `after`'s (read from
/// `book`): started, stopped or switched; `None` when the same account runs
/// (or none).
fn running_change(
    before: Option<&Run>,
    after: &Snapshot,
    book: Option<&TimeBook>,
) -> Option<TimerChange> {
    let came_to = |stopped: &Run| after.came_to(stopped, banked_since(stopped, after, book), book);
    match (before, after.run.as_ref()) {
        (None, None) => None,
        (None, Some(started)) => Some(TimerChange::started(started)),
        (Some(stopped), None) => Some(TimerChange::stopped(stopped, came_to(stopped))),
        (Some(stopped), Some(started)) if stopped.account != started.account => {
            Some(TimerChange::switched(stopped, came_to(stopped), started))
        }
        (Some(_), Some(_)) => None,
    }
}

/// What `stopped` banked, as `after` (read from `book`) has it: its
/// account's time on each day since it began, less what was there before.
fn banked_since(stopped: &Run, after: &Snapshot, book: Option<&TimeBook>) -> Banked {
    let now = banked_by_day(
        book,
        after.person.as_deref(),
        &stopped.account,
        &stopped.from,
    );
    Banked::of_days(
        now.iter().map(|(date, seconds)| {
            let before = stopped.banked.get(date).copied().unwrap_or(0);
            (date.as_str(), (seconds - before).max(0))
        }),
        &after.today,
    )
}

/// `person`'s banked seconds on `account` per day from `from` on, in `book`
/// (none before setup).
fn banked_by_day(
    book: Option<&TimeBook>,
    person: Option<&str>,
    account: &str,
    from: &str,
) -> BTreeMap<String, i64> {
    book.map(|book| track::banked_by_day(book, person, account, from))
        .unwrap_or_default()
}

/// The settings in the effective preferences' wire object.
fn settings_of(prefs: &Value) -> TimerSettings {
    let timer = &prefs["timer"];
    TimerSettings {
        books: invoicer_prefs::timer_books(prefs),
        hotkey: timer["hotkey"]
            .as_str()
            .map(str::trim)
            .filter(|hotkey| !hotkey.is_empty())
            .unwrap_or(TIMER_HOTKEY_DEFAULT)
            .to_string(),
        direct_keys: timer["direct-keys"].as_bool().unwrap_or(false),
        toast: timer["toast"].as_bool().unwrap_or(true),
        running_shows: RunningShows::from_prefs(prefs),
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
    let time = TimeBooks::open(vault, main)
        .map_err(|error| format!("The books at {path} can't be read: {error}"))?;
    Ok(Open {
        path: path.to_string(),
        time,
        name: books_name(file),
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

/// `now` in local epoch seconds (as
/// [`Moment::epoch_seconds`](ledgeline_core::time::timeclock::Moment::epoch_seconds)
/// counts them), with the fraction.
fn epoch_of(now: &NaiveDateTime) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "epoch seconds fit an f64")]
    let whole = moment_at(now).epoch_seconds() as f64;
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
