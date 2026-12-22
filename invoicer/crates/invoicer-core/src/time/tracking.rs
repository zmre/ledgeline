//! The tracker as every app drives it: the Invoicer's routes, its `time`
//! command line and Ledgeline Timer all call this, so a slot, slot 0 and
//! *start where the last entry ended* mean the same in each.
//!
//! On top of [`track`]'s writes:
//!
//! - **A slot or an account** ([`Target`]): a slot names the account in it
//!   ([`track::slot_accounts`]); an empty slot is [`TimeOpError::SlotEmpty`].
//! - **Toggle**: the running account stops; any other starts, switching
//!   when something runs (one save).
//! - **Slot 0** (*Other…*): an account started by name that no slot 1–9
//!   holds is remembered as slot 0 ([`Tracked::remember_other`]). The caller
//!   saves it to the books' `time.other`, each app through its own
//!   preferences session.
//! - **The last stop**: every stop is kept per machine
//!   ([`super::last_stop`]); snap goes back to it (the same day), and the
//!   resume hint names its account.
//! - **One writer at a time** on this machine: every write here holds
//!   [`LastStops::exclusive`], so the Invoicer and Ledgeline Timer pressing
//!   at once both land (the second reads what the first wrote).

use super::last_stop::{LastStop, LastStops};
use super::track::{self, SlotKind, TrackOutcome, TrackState};
use super::{TimeBooks, TimeOpError, TimePrefs, Written, parse_moment};
use ledgeline_core::time::model::TimeBook;
use ledgeline_core::time::timeclock::Moment;

/// What a tracker write is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A slot: `1`–`9`, or `0` (*Other…*'s account).
    Slot(u8),
    /// An account by name (*Other…*, a script).
    Account(String),
}

impl Target {
    /// The command line's argument: a slot number `0`–`9`, else an account
    /// (so `10` is an account named `10`).
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        match text.parse::<u8>() {
            Ok(key) if key <= 9 => Self::Slot(key),
            _ => Self::Account(text.to_string()),
        }
    }
}

/// One person's tracker over one set of books.
#[derive(Debug, Clone, Copy)]
pub struct Tracking<'a> {
    /// The books' time book.
    pub books: &'a TimeBooks,
    /// The book as already read (the app's cache), used first; `None`
    /// reads it when needed.
    pub book: Option<&'a TimeBook>,
    /// The person, the pins, slot 0 and the step.
    pub prefs: &'a TimePrefs,
    /// Where this machine keeps the last stop.
    pub stops: &'a LastStops,
}

/// What a tracker write did.
#[derive(Debug, Clone)]
pub struct Tracked {
    /// The write and its outcome.
    pub written: Written<TrackOutcome>,
    /// An account started by name that no slot 1–9 holds, and not slot 0's
    /// already: slot 0's from now on, for the caller to save as the books'
    /// `time.other`.
    pub remember_other: Option<String>,
    /// What went wrong after the write, for the log (the last stop not
    /// kept). The write is done either way.
    pub warnings: Vec<String>,
}

impl Tracked {
    /// Write [`Self::warnings`] to the log (stderr), each line led by the
    /// app's `prefix`.
    pub fn log_warnings(&self, prefix: &str) {
        for warning in &self.warnings {
            eprintln!("{prefix}: {warning}");
        }
    }
}

impl Tracking<'_> {
    fn person(&self) -> Option<&str> {
        self.prefs.person.as_deref()
    }

    /// Run `f` over the book given, else over the book read now. A cached
    /// book another app has written over since is read again by a write's
    /// revision check ([`TimeBooks::write`]).
    fn with_book<T>(
        &self,
        f: impl FnOnce(&TimeBook) -> Result<T, TimeOpError>,
    ) -> Result<T, TimeOpError> {
        match self.book {
            Some(book) => f(book),
            None => f(&self.books.require()?),
        }
    }

    /// Where my timer last stopped in these books, as far as this machine
    /// knows.
    #[must_use]
    pub fn last_stop(&self) -> Option<LastStop> {
        self.stops.get(&self.books.ledger_id(), self.person())
    }

    /// The account `target` names.
    ///
    /// # Errors
    /// [`TimeOpError::SlotEmpty`]; [`TimeOpError::BadRequest`] for a slot
    /// above 9 or a blank account; [`TimeOpError::NotSetUp`] before setup.
    pub fn account(&self, target: &Target) -> Result<String, TimeOpError> {
        self.with_book(|book| account_in(book, self.prefs, target))
    }

    /// What Track shows at `now`, the resume hint naming the last stop's
    /// account when there is one.
    ///
    /// # Errors
    /// When the roll-up doesn't parse.
    pub fn state(&self, now: &Moment) -> Result<TrackState, TimeOpError> {
        let loaded = match self.book {
            Some(_) => None,
            None => self.books.load()?,
        };
        let stopped = self.last_stop().map(|stop| stop.account);
        Ok(track::state(
            self.books,
            self.book.or(loaded.as_ref()),
            self.prefs,
            now,
            stopped.as_deref(),
        ))
    }

    /// Run `f` holding the tracker's write lock ([`LastStops::exclusive`]),
    /// over the book given (the app's cache, read before the lock), else as
    /// read under it. A write that finds a file changed since the book was
    /// read reads it again under the lock and runs again
    /// ([`TimeBooks::write`]), so what it writes starts from the files as
    /// they are, and what `f` reads after its writes is what they left, with
    /// no other app on this machine writing in between. The lock isn't re-entrant:
    /// inside `f`, write through `Locked`, never through `self`.
    ///
    /// # Errors
    /// [`TimeOpError::NotSetUp`] before setup; [`TimeOpError::Conflict`] when
    /// another app holds the lock for all of its wait ([`super::last_stop::Busy`]);
    /// whatever `f` refuses.
    pub fn exclusive<T>(
        &self,
        f: impl FnOnce(&Locked<'_>) -> Result<T, TimeOpError>,
    ) -> Result<T, TimeOpError> {
        self.stops
            .exclusive(|| {
                self.with_book(|book| {
                    f(&Locked {
                        tracking: *self,
                        book,
                    })
                })
            })
            .map_err(|busy| TimeOpError::Conflict(busy.to_string()))?
    }

    /// Toggle `target` at `now`: the running account stops; any other
    /// starts, stopping what runs ([`track::toggle`]).
    ///
    /// # Errors
    /// As [`Self::account`] and [`track::toggle`].
    pub fn toggle(&self, target: &Target, now: &Moment) -> Result<Tracked, TimeOpError> {
        self.exclusive(|locked| locked.toggle(target, now))
    }

    /// Start `target` at `now`, stopping what else runs; nothing when it
    /// already runs ([`track::start`]).
    ///
    /// # Errors
    /// As [`Self::account`] and [`track::start`].
    pub fn start(&self, target: &Target, now: &Moment) -> Result<Tracked, TimeOpError> {
        self.exclusive(|locked| locked.start(target, now))
    }

    /// Stop my timer at `at`, or discard it ([`track::stop`]).
    ///
    /// # Errors
    /// [`TimeOpError::Conflict`] when nothing runs.
    pub fn stop(&self, at: &Moment, discard: bool) -> Result<Tracked, TimeOpError> {
        self.exclusive(|locked| locked.stop(at, discard))
    }

    /// `+`/`−` on `target`: `minutes` (default the step); on the running
    /// account its start moves ([`track::adjust`]).
    ///
    /// # Errors
    /// As [`Self::account`] and [`track::adjust`].
    pub fn adjust(
        &self,
        target: &Target,
        minutes: Option<i64>,
        now: &Moment,
    ) -> Result<Tracked, TimeOpError> {
        self.exclusive(|locked| locked.adjust(target, minutes, now))
    }

    /// Snap my running timer's start back to `to`; else to the later of the
    /// last stop, when it was today (`now`'s date), and (timeclock) the end
    /// of my latest session ([`track::snap`]).
    ///
    /// # Errors
    /// [`TimeOpError::Conflict`] when nothing runs or no earlier end is
    /// known.
    pub fn snap(&self, to: Option<&Moment>, now: &Moment) -> Result<Tracked, TimeOpError> {
        self.exclusive(|locked| locked.snap(to, now))
    }

    /// Set the note of `target`'s line on `date` ([`track::note`]).
    ///
    /// # Errors
    /// As [`Self::account`] and [`track::note`].
    pub fn note(
        &self,
        target: &Target,
        date: &str,
        text: &str,
    ) -> Result<Written<()>, TimeOpError> {
        self.exclusive(|locked| locked.note(target, date, text))
    }

    /// Set the note of `account`'s line on `date`, only while it is my
    /// running timer ([`track::note_running`]): a panel showing a timer
    /// another app has since stopped can't write its note.
    ///
    /// # Errors
    /// [`TimeOpError::Conflict`] (`… is no longer running`); as
    /// [`track::note`].
    pub fn note_running(
        &self,
        account: &str,
        date: &str,
        text: &str,
    ) -> Result<Written<()>, TimeOpError> {
        self.exclusive(|locked| locked.note_running(account, date, text))
    }

    /// `written`, with slot 0 to remember (an account `chosen` by name and
    /// started, outside slots 1–9 in `book`) and its stop kept. A discard
    /// is no stop: nothing ended there, so snap and the resume hint keep the
    /// one before it.
    fn tracked(
        &self,
        book: &TimeBook,
        chosen: Option<(&Target, &str)>,
        written: Written<TrackOutcome>,
    ) -> Tracked {
        let remember_other = match chosen {
            Some((Target::Account(_), account))
                if written.done.started.is_some()
                    && !in_slots(book, self.prefs, account)
                    && self.prefs.other.as_deref() != Some(account) =>
            {
                Some(account.to_string())
            }
            _ => None,
        };
        let warnings = written
            .done
            .stopped
            .as_ref()
            .filter(|stopped| !stopped.discarded)
            .and_then(|stopped| {
                let stop = LastStop {
                    at: parse_moment(&stopped.at)?,
                    account: stopped.account.clone(),
                };
                self.stops
                    .record(&self.books.ledger_id(), self.person(), &stop)
                    .err()
            })
            .into_iter()
            .collect();
        Tracked {
            written,
            remember_other,
            warnings,
        }
    }
}

/// The tracker under its write lock, over the book read under it
/// ([`Tracking::exclusive`]): the same writes as [`Tracking`]'s, made
/// without taking the lock again.
#[derive(Debug, Clone, Copy)]
pub struct Locked<'a> {
    tracking: Tracking<'a>,
    book: &'a TimeBook,
}

impl Locked<'_> {
    /// The book given, else as read under the lock: what the next write
    /// starts from (one stale by then is read again by the write itself).
    #[must_use]
    pub fn book(&self) -> &TimeBook {
        self.book
    }

    fn person(&self) -> Option<&str> {
        self.tracking.person()
    }

    /// As [`Tracking::toggle`].
    ///
    /// # Errors
    /// As [`Tracking::toggle`].
    pub fn toggle(&self, target: &Target, now: &Moment) -> Result<Tracked, TimeOpError> {
        let account = account_in(self.book, self.tracking.prefs, target)?;
        let written = track::toggle(
            self.tracking.books,
            Some(self.book),
            self.person(),
            &account,
            now,
        )?;
        Ok(self
            .tracking
            .tracked(self.book, Some((target, &account)), written))
    }

    /// As [`Tracking::start`].
    ///
    /// # Errors
    /// As [`Tracking::start`].
    pub fn start(&self, target: &Target, now: &Moment) -> Result<Tracked, TimeOpError> {
        let account = account_in(self.book, self.tracking.prefs, target)?;
        let written = track::start(
            self.tracking.books,
            Some(self.book),
            self.person(),
            &account,
            now,
        )?;
        Ok(self
            .tracking
            .tracked(self.book, Some((target, &account)), written))
    }

    /// As [`Tracking::stop`].
    ///
    /// # Errors
    /// As [`Tracking::stop`].
    pub fn stop(&self, at: &Moment, discard: bool) -> Result<Tracked, TimeOpError> {
        let written = track::stop(
            self.tracking.books,
            Some(self.book),
            self.person(),
            at,
            discard,
        )?;
        Ok(self.tracking.tracked(self.book, None, written))
    }

    /// As [`Tracking::adjust`].
    ///
    /// # Errors
    /// As [`Tracking::adjust`].
    pub fn adjust(
        &self,
        target: &Target,
        minutes: Option<i64>,
        now: &Moment,
    ) -> Result<Tracked, TimeOpError> {
        let account = account_in(self.book, self.tracking.prefs, target)?;
        let written = track::adjust(
            self.tracking.books,
            Some(self.book),
            self.person(),
            &account,
            minutes.unwrap_or(self.tracking.prefs.step),
            now,
        )?;
        Ok(self.tracking.tracked(self.book, None, written))
    }

    /// `+`/`−` on my running timer, whichever it is when the write reads
    /// the files: its start moves by `minutes` (default the step)
    /// ([`track::adjust_running`]). Never banked time: with nothing running
    /// nothing is written.
    ///
    /// # Errors
    /// [`TimeOpError::Conflict`] when nothing runs; as [`track::adjust`].
    pub fn adjust_running(
        &self,
        minutes: Option<i64>,
        now: &Moment,
    ) -> Result<Tracked, TimeOpError> {
        let written = track::adjust_running(
            self.tracking.books,
            Some(self.book),
            self.person(),
            minutes.unwrap_or(self.tracking.prefs.step),
            now,
        )?;
        Ok(self.tracking.tracked(self.book, None, written))
    }

    /// As [`Tracking::snap`].
    ///
    /// # Errors
    /// As [`Tracking::snap`].
    pub fn snap(&self, to: Option<&Moment>, now: &Moment) -> Result<Tracked, TimeOpError> {
        let stopped = self
            .tracking
            .last_stop()
            .map(|stop| stop.at)
            .filter(|at| at.date == now.date);
        let written = track::snap(
            self.tracking.books,
            Some(self.book),
            self.person(),
            to,
            stopped.as_ref(),
        )?;
        Ok(self.tracking.tracked(self.book, None, written))
    }

    /// As [`Tracking::note`].
    ///
    /// # Errors
    /// As [`Tracking::note`].
    pub fn note(
        &self,
        target: &Target,
        date: &str,
        text: &str,
    ) -> Result<Written<()>, TimeOpError> {
        let account = account_in(self.book, self.tracking.prefs, target)?;
        track::note(
            self.tracking.books,
            Some(self.book),
            self.person(),
            &account,
            date,
            text,
        )
    }

    /// As [`Tracking::note_running`].
    ///
    /// # Errors
    /// As [`Tracking::note_running`].
    pub fn note_running(
        &self,
        account: &str,
        date: &str,
        text: &str,
    ) -> Result<Written<()>, TimeOpError> {
        track::note_running(
            self.tracking.books,
            Some(self.book),
            self.person(),
            account,
            date,
            text,
        )
    }
}

/// The account `target` names in `book`, for `prefs`' slots.
fn account_in(book: &TimeBook, prefs: &TimePrefs, target: &Target) -> Result<String, TimeOpError> {
    match target {
        Target::Account(account) => Some(account.trim())
            .filter(|account| !account.is_empty())
            .map(str::to_string)
            .ok_or_else(|| TimeOpError::BadRequest("name a slot (0–9) or an account".to_string())),
        Target::Slot(slot) if *slot > 9 => Err(TimeOpError::BadRequest("slot: 0–9".to_string())),
        Target::Slot(slot) => track::slot_accounts(book, prefs)
            .into_iter()
            .find(|(key, _, _)| key == slot)
            .and_then(|(_, _, account)| account)
            .ok_or(TimeOpError::SlotEmpty(*slot)),
    }
}

/// Whether a slot 1–9 holds `account`.
fn in_slots(book: &TimeBook, prefs: &TimePrefs, account: &str) -> bool {
    track::slot_accounts(book, prefs)
        .iter()
        .any(|(_, kind, held)| *kind != SlotKind::Other && held.as_deref() == Some(account))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_names_slots_0_to_9_and_anything_else_is_an_account() {
        assert_eq!(Target::parse(" 2 "), Target::Slot(2));
        assert_eq!(Target::parse("0"), Target::Slot(0));
        assert_eq!(Target::parse("10"), Target::Account("10".to_string()));
        assert_eq!(
            Target::parse("internal:admin"),
            Target::Account("internal:admin".to_string())
        );
    }
}
