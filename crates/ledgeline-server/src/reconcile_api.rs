//! Matching an account to its statement: which accounts, what could be on the
//! statement, what is ticked so far, why it is off, finishing it, taking it
//! back, and changing a period that is already matched. The rules are
//! [`ledgeline_core::reconcile`]'s; this module is routing and transport.
//!
//! # Signs
//!
//! An amount is `{"mantissa": "-4212", "places": 2}` (‑42.12). A field named
//! **`statement` is what the statement prints**, so on a card, a loan or
//! anything else with `owed: true` a positive number is money owed. Every other
//! amount has the journal's own sign, where money owed is negative.
//!
//! # Nothing is taken on trust
//!
//! `finish` works everything out again from the file. It takes the statement,
//! the ticks and the `revision` they were made in, and writes only when the
//! ticks come to the statement exactly and what it writes has been checked. A
//! journal that changed in a way that matters since the session was read, and a
//! second press, are both a `409` and write nothing. Refusals are `text/plain`,
//! worded for the person: `400` it can't be done as asked, `404` no such
//! account or statement, `409` read it again, `501` this server can't write.
//!
//! Every write is one save and one change to undo ([`crate::undo_api`]).
//!
//! # `GET /api/reconcile/accounts?today=2026-04-03`
//!
//! Every account that could have a statement, most in need first: one that no
//! longer matches, one half done, banks and cards by how much is new, the rest.
//! One entry per account and commodity. `today` defaults to the server's date.
//!
//! ```json
//! {
//!   "generation": "5a1c…",
//!   "canFinish": true,
//!   "suggestedDate": "2026-03-31",
//!   "accounts": [
//!     {
//!       "account": "assets:bank:checking",
//!       "commodity": "$",
//!       "kind": "bank",
//!       "owed": false,
//!       "reconciled": {
//!         "date": "2026-02-28",
//!         "statement": {"mantissa": "96000", "places": 2},
//!         "state": "matches",
//!         "off": null,
//!         "index": 12
//!       },
//!       "changed": false,
//!       "entriesSince": 14,
//!       "balance": {"mantissa": "85500", "places": 2},
//!       "lastEntry": "2026-04-02",
//!       "draft": {"date": "2026-03-31", "ticked": 5}
//!     }
//!   ]
//! }
//! ```
//!
//! - `kind`: `bank`, `card` or `other`. `canFinish` is false when the journal
//!   is read-only: a session can still be looked at.
//! - `reconciled` is the newest statement, or null. `state` is `matches`,
//!   `changed` (its entries now come to `off` more than it said) or `unknown`
//!   (it recorded no figure). `index` is the entry that closed it.
//! - `changed`: any statement of the account no longer matches, not just the
//!   newest. `GET /api/reconcile/changed` says which.
//! - The bank's own figure for a linked account is in `GET /api/sync`
//!   (`journalAccount`, `bankBalance`).
//!
//! # `GET /api/reconcile/session?account=&commodity=&date=&inclusive=&reopen=&today=`
//!
//! What could be on the statement of `date`. `inclusive` (take in subaccounts)
//! defaults to what the statement before did, else to whether there is money in
//! one. `reopen` is the date of the newest statement, to do it over: its entries
//! are ticked and `statement` is what it recorded. `today` is the person's own
//! day: a later `date` is refused, except the day after the newest statement,
//! so that an account reconciled through today can still be opened. Nothing is
//! written.
//!
//! ```json
//! {
//!   "generation": "5a1c…",
//!   "account": "assets:bank:checking",
//!   "commodity": "$",
//!   "date": "2026-03-31",
//!   "inclusive": false,
//!   "owed": false,
//!   "previous": {"date": "2026-02-28", "statement": {"mantissa": "96000", "places": 2}},
//!   "opening": {"mantissa": "96000", "places": 2},
//!   "statement": null,
//!   "revision": "9be2…",
//!   "adjustAgainst": "equity:balance adjustments",
//!   "rows": [
//!     {
//!       "id": "77f0…",
//!       "index": 14,
//!       "posting": 1,
//!       "fingerprint": "c04d…",
//!       "date": "2026-03-10",
//!       "description": "Corner Shop",
//!       "code": "",
//!       "account": "assets:bank:checking",
//!       "others": ["expenses:food"],
//!       "quantity": {"mantissa": "-4212", "places": 2},
//!       "group": "current",
//!       "ticked": true,
//!       "status": "cleared",
//!       "fromBank": true,
//!       "locked": null
//!     }
//!   ],
//!   "draft": {
//!     "date": "2026-03-31",
//!     "reopen": null,
//!     "statement": {"mantissa": "85500", "places": 2},
//!     "ticked": ["77f0…"],
//!     "lost": [
//!       {
//!         "id": "1d3b…",
//!         "date": "2026-03-12",
//!         "quantity": {"mantissa": "-900", "places": 2},
//!         "description": "Pier 9"
//!       }
//!     ]
//!   }
//! }
//! ```
//!
//! - The page's sum is `opening` plus each ticked row's `quantity`; it matches
//!   when that is `statement` (negated when `owed`).
//! - `opening` is what the statement before is made of today. When that isn't
//!   `previous.statement`, something in it changed.
//! - `group`: `waiting` (left off an earlier statement), `older` (dated in an
//!   earlier one's period, never reconciled), `current`, or `after` (dated up to
//!   a week later; it can't be ticked without changing its date).
//! - `adjustAgainst`: the account to offer `POST /api/reconcile/adjust`. The one
//!   the newest adjustment used, else the one these books keep for it.
//! - `ticked` is where to start when there is no draft. `id` is what a tick is
//!   kept under (entries that say the same share all of it before a `#`),
//!   `posting` counts the postings the file writes.
//! - `locked`: why the entry can't be edited here (`csv`, `outsideFolder`,
//!   `readOnly`), or null. It can be ticked; finishing refuses, and says why, if
//!   it would need a mark or a tag.
//! - `draft` is what is half done on this device, or null: of the statement
//!   asked for when there is one (`reopen` says which, not the date, which can
//!   still change), else of another of the account's. `lost` was ticked and is
//!   no longer there to tick.
//! - `revision` stands for the account, the day and every row. A finish or an
//!   adjustment for another day than the ticks were made for is refused.
//!
//! # `PUT /api/reconcile/draft`
//!
//! Keeps the ticks. `statement` is null until it is typed. The ids in `lost`
//! stay lost when they are sent as `lost`; left out, they are forgotten.
//!
//! ```json
//! {
//!   "account": "assets:bank:checking",
//!   "commodity": "$",
//!   "date": "2026-03-31",
//!   "inclusive": false,
//!   "reopen": null,
//!   "statement": {"mantissa": "85500", "places": 2},
//!   "ticked": ["77f0…"]
//! }
//! ```
//!
//! answers `{"ticked": 1}`. One with a `reopen` is kept beside the account's
//! next statement, not in place of it.
//! `DELETE /api/reconcile/draft?account=&commodity=&reopen=` answers
//! `{"removed": true}`. Finishing removes it too.
//!
//! # `POST /api/reconcile/explain`
//!
//! The same body as a draft, with a `statement`, and optionally `today`: a day
//! in another year is said with its year. It defaults to the server's date.
//!
//! ```json
//! {
//!   "difference": {"mantissa": "-700", "places": 2},
//!   "explanations": [
//!     {
//!       "kind": "unticked",
//!       "fact": false,
//!       "message": "Is “Bookshop” on March 20, for $-7.00, on your statement? With it ticked, everything matches.",
//!       "entries": [
//!         {"index": 17, "fingerprint": "a81e…", "date": "2026-03-20", "description": "Bookshop"}
//!       ],
//!       "fix": {"type": "tick", "ids": ["02ce…"]}
//!     }
//!   ],
//!   "partial": false,
//!   "exact": {"which": "cleared", "ids": ["77f0…", "02ce…"]},
//!   "revision": "9be2…"
//! }
//! ```
//!
//! - `difference` is the statement less what is ticked. Zero: nothing to
//!   explain, and the rest is empty or null.
//! - `fact` is true for the one thing that is known, a changed starting balance.
//!   Everything else is a guess, worded as a question. Show it as one.
//! - `partial`: it stopped looking at a time limit, or at too many entries. Say
//!   so rather than that nothing was found.
//! - `fix.type` and what comes with it: `tick` and `untick` (`ids`), `show` (look
//!   at `entries`), `delete` (`index`, `fingerprint`), `statement` (`statement`:
//!   type this instead), `date` (`date`: the statement ends then), `add`
//!   (`quantity`: a missing entry), `changed` (go to what changed before).
//! - `exact` is the one ready-made set of ticks that comes to the statement:
//!   `cleared`, `fromBank`, `clearedOrFromBank` or `all`. Null when none does or
//!   two do.
//!
//! # `POST /api/reconcile/adjust`
//!
//! Writes the difference off: a draft's body with a `statement`, the session's
//! `revision`, and `against`, the other account. It adds a cleared entry named
//! "Balance adjustment" on the statement's date, for exactly what the statement
//! is off by. Answers `{"generation": …, "undo": …}`. A 400 says why it
//! wouldn't: nothing is off, `against` is reconciled for that day itself, or a
//! balance the journal gives would no longer be right.
//!
//! # `POST /api/reconcile/finish`
//!
//! The same body again, with the session's `revision`, and `markCleared`
//! (default true): give each ticked entry a `*`. A `date` after `today`, the
//! person's, is refused.
//!
//! ```json
//! {
//!   "account": "assets:bank:checking",
//!   "commodity": "$",
//!   "date": "2026-03-31",
//!   "inclusive": false,
//!   "reopen": null,
//!   "statement": {"mantissa": "85500", "places": 2},
//!   "ticked": ["77f0…", "02ce…"],
//!   "revision": "9be2…",
//!   "markCleared": true
//! }
//! ```
//!
//! answers
//!
//! ```json
//! {
//!   "generation": "c7d9…",
//!   "account": "assets:bank:checking",
//!   "commodity": "$",
//!   "date": "2026-03-31",
//!   "statement": {"mantissa": "85500", "places": 2},
//!   "ticked": 2,
//!   "marked": 1,
//!   "outstanding": 3,
//!   "index": 21,
//!   "undo": {"id": 1767052800001, "what": "Reconciled checking through Mar 31, 2026"}
//! }
//! ```
//!
//! `index` is the entry that closes it, and `outstanding` how many entries wait
//! for the next statement.
//!
//! # `POST /api/reconcile/remove`
//!
//! `{"account": "assets:bank:checking", "commodity": "$", "date": "2026-03-31"}`
//! takes back the newest statement: its closing entry and the tags it wrote.
//! Entries stay marked cleared. Answers `{"generation": …, "undo": …}`.
//!
//! # `POST /api/reconcile/check`
//!
//! Would this change reach a reconciled period? Asked before saving; writes
//! nothing. The body is one of `change`, a change not made yet, or `entries`,
//! entries already there that broke a period. A `change` is one of
//!
//! ```json
//! {"change": {"add": {"date": "2026-02-10", "postings": []}}}
//! {"change": {"replace": {"index": 14, "fingerprint": "c04d…", "transaction": {}}}}
//! {"change": {"delete": {"index": 14, "fingerprint": "c04d…"}}}
//! {"change": {"edits": [{"index": 14, "fingerprint": "c04d…", "ops": []}]}}
//! {"entries": [{"index": 14, "fingerprint": "c04d…"}]}
//! ```
//!
//! where `add` and `transaction` are `POST /api/transactions`' body and `edits`
//! are `POST /api/transactions/batch`'s. It answers
//!
//! ```json
//! {
//!   "affected": [
//!     {
//!       "account": "assets:bank:checking",
//!       "commodity": "$",
//!       "date": "2026-02-28",
//!       "statementOff": {"mantissa": "-900", "places": 2},
//!       "bookOff": {"mantissa": "-900", "places": 2},
//!       "removed": false,
//!       "newest": true
//!     }
//!   ],
//!   "canSetAside": true,
//!   "why": null
//! }
//! ```
//!
//! - `affected`: the first period of each account it reaches. Empty: save as
//!   usual. With `statementOff` not zero the statement would no longer match;
//!   with `bookOff` not zero hledger would refuse the journal; `removed`: the
//!   change deletes the entry that closed it. `newest`: it is the account's
//!   newest statement, so it can be reopened. A change after which the period
//!   matches, such as deleting what broke it, reaches nothing.
//! - `canSetAside`: `absorb` can take the same body. When it can't, `why` says
//!   why, and the way out is to reopen the statement or to change nothing.
//!
//! # `POST /api/reconcile/absorb`
//!
//! The body of `check`. Makes the change, or takes the entries that are there,
//! and records that they were *not on that statement*: they wait for the next
//! one, and the balances recorded since move with them. The statement's own
//! figure never changes. Answers `{"generation": …, "index": 14, "undo": …}`,
//! where `index` is the entry added, replaced or edited (null for more than
//! one, and for a deleted one). `edits` also answer `edited`, as
//! `POST /api/transactions/batch` does.
//!
//! # `GET /api/reconcile/changed?account=&commodity=`
//!
//! The periods that no longer match and differ from the one before, so a change
//! is named once and not again in every later statement. Without `account`,
//! every account's.
//!
//! ```json
//! {
//!   "generation": "5a1c…",
//!   "periods": [
//!     {
//!       "account": "assets:bank:checking",
//!       "commodity": "$",
//!       "date": "2026-02-28",
//!       "index": 12,
//!       "statement": {"mantissa": "96000", "places": 2},
//!       "off": {"mantissa": "-900", "places": 2},
//!       "likely": [
//!         {
//!           "index": 9,
//!           "fingerprint": "e2b7…",
//!           "date": "2026-02-10",
//!           "description": "Pier 9",
//!           "quantity": {"mantissa": "-900", "places": 2},
//!           "uncleared": true,
//!           "likeIndex": null,
//!           "whole": true
//!         }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! What the books said before isn't kept, so `likely` is never more than that:
//! entries without a `*`, or that look like a copy of `likeIndex`. `whole`: it
//! alone is exactly `off`.

use crate::edit_api::{
    bound, current, describe, find_transaction, insertion_index, json_body, keep_sorted,
    lock_editor, redacted, save_change, settled,
};
use crate::error::AppError;
use crate::reports_api::{compute, parse_date, today_utc};
use crate::review_api::edited_txns;
use crate::undo_api::{Undoable, counted, named};
use crate::{AppState, Snapshot, generation_of};
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use ledgeline_core::assertions::effective_date;
use ledgeline_core::edit_wire::{
    AddRequest, BatchEditIn, EditOpIn, WireDec, WireDecIn, apply_edits, build_transaction,
    check_edits, dec_from_wire, refuse_generated,
};
use ledgeline_core::model::{Commodity, Journal, Tindex, Transaction};
use ledgeline_core::pinned::read_held;
use ledgeline_core::reconcile::draft::{self, Draft, Drafts, Tick};
use ledgeline_core::reconcile::explain::TIME_LIMIT;
use ledgeline_core::reconcile::periods::{PeriodState, causes, check_periods};
use ledgeline_core::reconcile::session::{has_come, is_owed, latest_today};
use ledgeline_core::reconcile::{
    self, AccountKind, Ask, Books, Checkpoints, Fix, Group, Locked, ReconcileError, Session,
    Touched, words,
};
use ledgeline_core::reimport::status_word;
use ledgeline_core::reports::periods::add_days;
use ledgeline_core::{Dec, DecError, Fingerprint, JournalEditor};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::ErrorKind;
use std::sync::Arc;

/// Room for every tick of a statement of 100,000 entries.
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

impl From<ReconcileError> for AppError {
    fn from(error: ReconcileError) -> Self {
        let message = error.to_string();
        match error {
            ReconcileError::Edit(error) => error.into(),
            ReconcileError::Changed
            | ReconcileError::AlreadyReconciled { .. }
            | ReconcileError::NotNewest { .. } => Self::Conflict(message),
            ReconcileError::Empty { .. } | ReconcileError::NoSuchPeriod { .. } => {
                Self::NotFound(message)
            }
            _ => Self::BadRequest(message),
        }
    }
}

// ---------------------------------------------------------------------------
// The books, as these routes read them
// ---------------------------------------------------------------------------

/// The journal and the editor that holds its text, of one moment.
struct Read {
    snapshot: Arc<Snapshot>,
    /// Its own copy, so the lock is not held while it is worked on. `None` when
    /// the server can't write.
    editor: Option<JournalEditor>,
}

impl Read {
    fn of(state: &AppState) -> Result<Self, AppError> {
        let guard = lock_editor(state)?;
        Ok(Self {
            snapshot: state.snapshot(),
            editor: guard.clone(),
        })
    }

    fn journal(&self) -> &Arc<Journal> {
        self.editor
            .as_ref()
            .map_or(&self.snapshot.raw, JournalEditor::journal)
    }

    fn generation(&self) -> String {
        generation_of(&self.snapshot.etag).to_string()
    }

    fn session(&self, ask: &Ask, reopen: Option<&str>) -> Result<Session, AppError> {
        Ok(match (&self.editor, reopen) {
            (Some(editor), _) => reconcile::open(editor, ask, reopen)?,
            (None, None) => Session::of(&self.snapshot.raw, ask, &|_: &Transaction| {
                Some(Locked::ReadOnly)
            })?,
            (None, Some(_)) => return Err(crate::error::editing_disabled()),
        })
    }

    /// The tokens of the transactions at `positions`, by position.
    fn fingerprints(&self, positions: impl IntoIterator<Item = usize>) -> HashMap<usize, String> {
        let Some(editor) = &self.editor else {
            return HashMap::new();
        };
        let positions: Vec<usize> = BTreeSet::from_iter(positions).into_iter().collect();
        let indices: Vec<Tindex> = positions
            .iter()
            .map(|&at| self.journal().transactions[at].index)
            .collect();
        positions
            .into_iter()
            .zip(editor.transaction_fingerprints(&indices))
            .filter_map(|(at, fingerprint)| Some((at, fingerprint.as_ref()?.token())))
            .collect()
    }
}

/// How the books are read and kept, for what is written to survive.
fn books(state: &AppState) -> Books {
    Books {
        auto: state.snapshot().auto.in_force,
        sorted: crate::ui_prefs::auto_sort_journal(state),
    }
}

fn overflow(error: DecError) -> AppError {
    AppError::Internal(error.to_string())
}

/// `quantity` between the journal's sign and the statement's: the same both
/// ways.
fn printed(owed: bool, quantity: Dec) -> Result<Dec, AppError> {
    if owed {
        Dec::zero().sub(quantity).map_err(overflow)
    } else {
        Ok(quantity)
    }
}

/// A statement as a request names it: [`explain`], [`finish`] and the draft.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatementIn {
    account: String,
    commodity: String,
    date: String,
    #[serde(default)]
    inclusive: Option<bool>,
    #[serde(default)]
    reopen: Option<String>,
    #[serde(default)]
    statement: Option<WireDecIn>,
    ticked: Vec<String>,
    /// For a draft: what was ticked and is gone.
    #[serde(default)]
    lost: Vec<String>,
    /// The person's date: whose year needn't be said, and after which no
    /// statement ends.
    #[serde(default)]
    today: Option<String>,
}

/// The day it is for the person: what their page sends, but never one that it
/// isn't anywhere yet. Without it, the latest it could be.
fn own_day(today: Option<&String>) -> Result<String, AppError> {
    Ok(parse_date("today", today.cloned(), latest_today)?.min(latest_today()))
}

impl StatementIn {
    fn ask(&self) -> Ask {
        Ask {
            account: self.account.clone(),
            commodity: Commodity(self.commodity.clone()),
            date: self.date.clone(),
            inclusive: self.inclusive,
        }
    }

    /// The balance in the journal's sign.
    fn statement(&self, owed: bool) -> Result<Option<Dec>, AppError> {
        self.statement
            .as_ref()
            .map(|typed| printed(owed, dec_from_wire(typed)?))
            .transpose()
    }

    fn typed(&self, owed: bool) -> Result<Dec, AppError> {
        self.statement(owed)?.ok_or_else(|| {
            AppError::BadRequest("type the balance your statement shows first".to_string())
        })
    }

    fn ticked(&self) -> HashSet<String> {
        self.ticked.iter().cloned().collect()
    }
}

// ---------------------------------------------------------------------------
// The draft file
// ---------------------------------------------------------------------------

/// This device's draft file, for a server that can write.
struct DraftFile(Arc<ledgeline_sync::runner::shared::DeviceStore>);

impl DraftFile {
    /// `None` when there is nowhere to keep one. The editor may be locked.
    fn of(state: &AppState) -> Option<Self> {
        ledgeline_sync::runner::device_store(state).map(Self)
    }

    fn name(&self) -> String {
        draft::file_name(self.0.me())
    }

    fn path(&self) -> std::io::Result<ledgeline_core::vault::VaultPath> {
        self.0
            .location()
            .root_dir()
            .child(&self.name())
            .map_err(std::io::Error::other)
    }

    /// What is in it: nothing when there is none, or when it isn't a draft
    /// file. One that can't be read is an error, or its ticks would be saved
    /// over.
    fn read(&self) -> std::io::Result<Drafts> {
        let cap = u64::try_from(draft::MAX_FILE_BYTES).unwrap_or(u64::MAX);
        let path = self.path()?;
        let vault = self.0.location().vault();
        match read_held(|| vault.read_pinned(&path, Some(cap)).map_err(Into::into)) {
            Ok((bytes, _)) => Ok(String::from_utf8(bytes)
                .map(|text| Drafts::parse(&text))
                .unwrap_or_default()),
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::FileTooLarge) => {
                Ok(Drafts::default())
            }
            Err(error) => Err(error),
        }
    }

    fn write(&self, drafts: &Drafts) -> std::io::Result<()> {
        let path = self.path()?;
        let vault = self.0.location().vault();
        match drafts.to_text() {
            Some(text) => vault.write_atomic(&path, text.as_bytes()).map(drop)?,
            None => match vault.remove_file(&path) {
                Err(error) if !error.is_not_found() => return Err(error.into()),
                _ => {}
            },
        }
        Ok(())
    }

    /// Take out the drafts `remove` does, and say whether there were any.
    fn forget(&self, remove: impl FnOnce(&mut Drafts) -> bool) -> std::io::Result<bool> {
        let mut drafts = self.read()?;
        let removed = remove(&mut drafts);
        if removed {
            self.write(&drafts)?;
        }
        Ok(removed)
    }
}

/// The drafts kept here. Read-only books have none: they can't be finished.
fn kept(state: &AppState, can_finish: bool) -> Result<Drafts, AppError> {
    can_finish
        .then(|| DraftFile::of(state))
        .flatten()
        .map_or_else(
            || Ok(Drafts::default()),
            |file| file.read().map_err(|error| unread(&file, &error)),
        )
}

fn unread(file: &DraftFile, error: &std::io::Error) -> AppError {
    let message = format!(
        "the ticks kept on this device couldn't be read ({}), and they are left as they are. Try \
         again in a moment. If it goes on, delete {} beside your journal: only the ticks of \
         statements you haven't finished are lost",
        error.kind(),
        file.name()
    );
    AppError::unless_not_downloaded(error, AppError::Internal(message))
}

fn unsaved(error: std::io::Error) -> AppError {
    let message = format!("your ticks couldn't be saved ({})", error.kind());
    AppError::unless_not_downloaded(&error, AppError::Internal(message))
}

// ---------------------------------------------------------------------------
// GET /api/reconcile/accounts
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct AccountsQuery {
    today: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountsBody {
    generation: String,
    can_finish: bool,
    suggested_date: String,
    accounts: Vec<AccountOut>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountOut {
    account: String,
    commodity: String,
    kind: AccountKind,
    owed: bool,
    reconciled: Option<ReconciledOut>,
    changed: bool,
    entries_since: usize,
    balance: WireDec,
    last_entry: Option<String>,
    draft: Option<DraftCount>,
}

#[derive(Serialize)]
struct ReconciledOut {
    date: String,
    statement: Option<WireDec>,
    state: &'static str,
    off: Option<WireDec>,
    index: u32,
}

#[derive(Serialize)]
struct DraftCount {
    date: String,
    ticked: usize,
}

/// `GET /api/reconcile/accounts`.
pub(crate) async fn accounts(
    State(state): State<AppState>,
    Query(query): Query<AccountsQuery>,
) -> Result<Json<AccountsBody>, AppError> {
    let today = parse_date("today", query.today, today_utc)?;
    compute(move || {
        let snapshot = state.snapshot();
        let journal = &snapshot.raw;
        let can_finish = state.editing_enabled();
        let drafts = kept(&state, can_finish)?;
        let accounts = reconcile::overview(journal, &drafts, &today)
            .map_err(overflow)?
            .into_iter()
            .map(|one| {
                let draft = drafts.first(&one.account, &one.commodity);
                Ok(AccountOut {
                    reconciled: one
                        .reconciled
                        .map(|newest| {
                            let (state, off) = match newest.state {
                                PeriodState::Matches => ("matches", None),
                                PeriodState::Off(off) => ("changed", Some(off.into())),
                                PeriodState::Unknown => ("unknown", None),
                            };
                            Ok::<_, AppError>(ReconciledOut {
                                statement: newest
                                    .statement
                                    .map(|said| printed(one.owed, said))
                                    .transpose()?
                                    .map(WireDec::from),
                                date: newest.date,
                                state,
                                off,
                                index: journal.transactions[newest.position].index.0,
                            })
                        })
                        .transpose()?,
                    draft: draft.map(|draft| DraftCount {
                        date: draft.date.clone(),
                        ticked: draft.ticked.len(),
                    }),
                    account: one.account,
                    commodity: one.commodity.0,
                    kind: one.kind,
                    owed: one.owed,
                    changed: one.changed,
                    entries_since: one.since,
                    balance: one.balance.into(),
                    last_entry: one.last,
                })
            })
            .collect::<Result<_, AppError>>()?;
        Ok(AccountsBody {
            generation: generation_of(&snapshot.etag).to_string(),
            can_finish,
            suggested_date: last_month_end(&today),
            accounts,
        })
    })
    .await
}

fn last_month_end(today: &str) -> String {
    let month = today.get(..7).unwrap_or(today);
    add_days(&format!("{month}-01"), -1)
}

// ---------------------------------------------------------------------------
// GET /api/reconcile/session
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct SessionQuery {
    account: String,
    commodity: String,
    date: String,
    inclusive: Option<bool>,
    reopen: Option<String>,
    today: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionBody {
    generation: String,
    account: String,
    commodity: String,
    date: String,
    inclusive: bool,
    owed: bool,
    previous: Option<PreviousOut>,
    opening: WireDec,
    statement: Option<WireDec>,
    revision: String,
    adjust_against: String,
    rows: Vec<RowOut>,
    draft: Option<DraftOut>,
}

#[derive(Serialize)]
struct PreviousOut {
    date: String,
    statement: Option<WireDec>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowOut {
    id: String,
    index: u32,
    posting: usize,
    fingerprint: Option<String>,
    date: String,
    description: String,
    code: String,
    account: String,
    others: Vec<String>,
    quantity: WireDec,
    group: Group,
    ticked: bool,
    status: &'static str,
    from_bank: bool,
    locked: Option<Locked>,
}

#[derive(Serialize)]
struct DraftOut {
    date: String,
    reopen: Option<String>,
    statement: Option<WireDec>,
    ticked: Vec<String>,
    lost: Vec<LostOut>,
}

#[derive(Serialize)]
struct LostOut {
    id: String,
    date: String,
    quantity: WireDec,
    description: String,
}

/// `GET /api/reconcile/session`.
pub(crate) async fn session(
    State(state): State<AppState>,
    Query(query): Query<SessionQuery>,
) -> Result<Json<SessionBody>, AppError> {
    compute(move || redacted(&state, session_body(&state, &query))).await
}

fn session_body(state: &AppState, query: &SessionQuery) -> Result<SessionBody, AppError> {
    let read = Read::of(state)?;
    let ask = Ask {
        account: query.account.clone(),
        commodity: Commodity(query.commodity.clone()),
        date: query.date.clone(),
        inclusive: query.inclusive,
    };
    // One that was finished so can still be opened, to give it another day, and
    // so can the day after the newest: from there that one can be taken back.
    let next = Checkpoints::find(read.journal())
        .latest(&ask.account, &ask.commodity)
        .map(|newest| add_days(&newest.date, 1));
    if query.reopen.as_ref() != Some(&ask.date) && next.as_ref() != Some(&ask.date) {
        has_come(&ask.date, &own_day(query.today.as_ref())?)?;
    }
    let session = read.session(&ask, query.reopen.as_deref())?;
    let journal = read.journal();
    let wire = |quantity: Dec| printed(session.owed, quantity).map(WireDec::from);
    let recorded = query.reopen.as_ref().and_then(|_| {
        Checkpoints::find(journal)
            .latest(&session.account, &session.commodity)
            .and_then(|newest| newest.statement)
    });
    let drafts = kept(state, read.editor.is_some())?;
    let draft = drafts
        .get(
            &session.account,
            &session.commodity,
            query.reopen.as_deref(),
        )
        .or_else(|| drafts.first(&session.account, &session.commodity))
        .map(|draft| {
            let (kept, lost) = draft.resume(&session);
            Ok::<_, AppError>(DraftOut {
                date: draft.date.clone(),
                reopen: draft.reopen.clone(),
                statement: draft.statement.map(wire).transpose()?,
                ticked: session
                    .rows
                    .iter()
                    .filter(|row| kept.contains(&row.id))
                    .map(|row| row.id.clone())
                    .collect(),
                lost: lost
                    .into_iter()
                    .map(|tick| LostOut {
                        id: tick.id.clone(),
                        date: tick.date.clone(),
                        quantity: tick.quantity.into(),
                        description: tick.description.clone(),
                    })
                    .collect(),
            })
        })
        .transpose()?;
    let fingerprints = read.fingerprints(session.rows.iter().map(|row| row.position));
    let rows = session
        .rows
        .iter()
        .map(|row| {
            let txn = &journal.transactions[row.position];
            let account = &txn.postings[row.posting].account.0;
            let mut others: Vec<String> = Vec::new();
            for posting in &txn.postings {
                let other = &posting.account.0;
                if other != account && !others.contains(other) {
                    others.push(other.clone());
                }
            }
            RowOut {
                id: row.id.clone(),
                index: txn.index.0,
                posting: row.posting,
                fingerprint: fingerprints.get(&row.position).cloned(),
                date: row.date.clone(),
                description: txn.description.clone(),
                code: txn.code.clone(),
                account: account.clone(),
                others,
                quantity: row.quantity.into(),
                group: row.group,
                ticked: row.ticked,
                status: status_word(row.status),
                from_bank: row.from_bank,
                locked: row.locked,
            }
        })
        .collect();
    Ok(SessionBody {
        generation: read.generation(),
        previous: session
            .previous
            .as_ref()
            .map(|previous| {
                Ok::<_, AppError>(PreviousOut {
                    date: previous.date.clone(),
                    statement: previous.statement.map(wire).transpose()?,
                })
            })
            .transpose()?,
        opening: session.opening.into(),
        statement: recorded.map(wire).transpose()?,
        adjust_against: reconcile::usual_account(journal),
        rows,
        draft,
        account: session.account,
        commodity: session.commodity.0,
        date: session.date,
        inclusive: session.inclusive,
        owed: session.owed,
        revision: session.revision,
    })
}

// ---------------------------------------------------------------------------
// PUT and DELETE /api/reconcile/draft
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub(crate) struct DraftSaved {
    ticked: usize,
}

/// `PUT /api/reconcile/draft`.
pub(crate) async fn save_draft(
    State(state): State<AppState>,
    payload: Result<Json<StatementIn>, JsonRejection>,
) -> Result<Json<DraftSaved>, AppError> {
    let request = json_body(payload)?;
    compute(move || redacted(&state, draft_saved(&state, &request))).await
}

fn draft_saved(state: &AppState, request: &StatementIn) -> Result<DraftSaved, AppError> {
    // Held throughout: two saves of the one file must not cross.
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    let file = DraftFile::of(state).ok_or_else(|| {
        AppError::EditingDisabled(
            "this device has no folder to keep your ticks in, so finish in one go".to_string(),
        )
    })?;
    let session = reconcile::open(editor, &request.ask(), request.reopen.as_deref())?;
    let mut drafts = file.read().map_err(|error| unread(&file, &error))?;
    let earlier = drafts.get(
        &session.account,
        &session.commodity,
        request.reopen.as_deref(),
    );
    let asked = request.ticked();
    let journal = editor.journal();
    let mut ticked: Vec<Tick> = session
        .rows
        .iter()
        .filter(|row| asked.contains(&row.id))
        .map(|row| Tick {
            id: row.id.clone(),
            date: row.date.clone(),
            quantity: row.quantity,
            description: journal.transactions[row.position].description.clone(),
        })
        .collect();
    let there: HashSet<&str> = session.rows.iter().map(|row| row.id.as_str()).collect();
    let gone = |wanted: &dyn Fn(&String) -> bool| {
        let mut seen: HashSet<&str> = HashSet::new();
        earlier
            .iter()
            .flat_map(|draft| draft.ticked.iter().chain(&draft.lost))
            .filter(|tick| wanted(&tick.id) && !there.contains(tick.id.as_str()))
            .filter(|tick| seen.insert(tick.id.as_str()))
            .cloned()
            .collect::<Vec<Tick>>()
    };
    // Changed since the page read it: it may be another's of them by now.
    ticked.extend(gone(&|id| asked.contains(id)));
    let lost = gone(&|id| request.lost.contains(id) && !asked.contains(id));
    let count = ticked.len();
    drafts.put(Draft {
        statement: request.statement(session.owed)?,
        inclusive: request.inclusive,
        reopen: request.reopen.clone(),
        ticked,
        lost,
        account: session.account,
        commodity: session.commodity,
        date: session.date,
    });
    file.write(&drafts).map_err(unsaved)?;
    Ok(DraftSaved { ticked: count })
}

#[derive(Deserialize)]
pub(crate) struct DraftQuery {
    account: String,
    commodity: String,
    reopen: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct DraftRemoved {
    removed: bool,
}

/// `DELETE /api/reconcile/draft`.
pub(crate) async fn discard_draft(
    State(state): State<AppState>,
    Query(query): Query<DraftQuery>,
) -> Result<Json<DraftRemoved>, AppError> {
    compute(move || {
        let mut guard = lock_editor(&state)?;
        bound(&mut guard)?;
        let removed = match DraftFile::of(&state) {
            Some(file) => file
                .forget(|drafts| {
                    drafts.remove(
                        &query.account,
                        &Commodity(query.commodity),
                        query.reopen.as_deref(),
                    )
                })
                .map_err(unsaved)?,
            None => false,
        };
        Ok(DraftRemoved { removed })
    })
    .await
}

// ---------------------------------------------------------------------------
// POST /api/reconcile/explain
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub(crate) struct ExplainBody {
    difference: WireDec,
    explanations: Vec<IdeaOut>,
    partial: bool,
    exact: Option<ExactOut>,
    revision: String,
}

#[derive(Serialize)]
struct IdeaOut {
    kind: reconcile::explain::Kind,
    fact: bool,
    message: String,
    entries: Vec<EntryOut>,
    fix: FixOut,
}

/// An entry an answer names, addressed the way an edit addresses it.
#[derive(Serialize)]
struct EntryOut {
    index: u32,
    fingerprint: Option<String>,
    date: String,
    description: String,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum FixOut {
    Tick {
        ids: Vec<String>,
    },
    Untick {
        ids: Vec<String>,
    },
    Show,
    Delete {
        index: u32,
        fingerprint: Option<String>,
    },
    Statement {
        statement: WireDec,
    },
    Date {
        date: String,
    },
    Add {
        quantity: WireDec,
    },
    Changed,
}

#[derive(Serialize)]
struct ExactOut {
    which: reconcile::explain::Which,
    ids: Vec<String>,
}

/// `POST /api/reconcile/explain`.
pub(crate) async fn explain(
    State(state): State<AppState>,
    payload: Result<Json<StatementIn>, JsonRejection>,
) -> Result<Json<ExplainBody>, AppError> {
    let request = json_body(payload)?;
    compute(move || redacted(&state, explained(&state, &request))).await
}

fn explained(state: &AppState, request: &StatementIn) -> Result<ExplainBody, AppError> {
    let read = Read::of(state)?;
    let session = read.session(&request.ask(), request.reopen.as_deref())?;
    let journal = read.journal();
    let statement = request.typed(session.owed)?;
    let today = parse_date("today", request.today.clone(), today_utc)?;
    let ticked = request.ticked();
    let explained = reconcile::explain(journal, &session, statement, &ticked, &today, TIME_LIMIT)
        .map_err(overflow)?;
    let named = explained.ideas.iter().flat_map(|idea| {
        let deleted = match idea.fix {
            Fix::Delete(at) => Some(at),
            _ => None,
        };
        idea.positions.iter().copied().chain(deleted)
    });
    let fingerprints = read.fingerprints(named);
    let explanations = explained
        .ideas
        .into_iter()
        .map(|idea| {
            Ok(IdeaOut {
                kind: idea.kind,
                fact: idea.fact,
                message: idea.message,
                entries: idea
                    .positions
                    .iter()
                    .map(|&at| {
                        let txn = &journal.transactions[at];
                        EntryOut {
                            index: txn.index.0,
                            fingerprint: fingerprints.get(&at).cloned(),
                            date: txn.date.clone(),
                            description: txn.description.clone(),
                        }
                    })
                    .collect(),
                fix: match idea.fix {
                    Fix::Tick(ids) => FixOut::Tick { ids },
                    Fix::Untick(ids) => FixOut::Untick { ids },
                    Fix::Show => FixOut::Show,
                    Fix::Delete(at) => FixOut::Delete {
                        index: journal.transactions[at].index.0,
                        fingerprint: fingerprints.get(&at).cloned(),
                    },
                    Fix::Statement(balance) => FixOut::Statement {
                        statement: printed(session.owed, balance)?.into(),
                    },
                    Fix::Date(date) => FixOut::Date { date },
                    Fix::Add(quantity) => FixOut::Add {
                        quantity: quantity.into(),
                    },
                    Fix::Changed => FixOut::Changed,
                },
            })
        })
        .collect::<Result<_, AppError>>()?;
    Ok(ExplainBody {
        difference: explained.difference.into(),
        explanations,
        partial: explained.partial,
        exact: explained.exact.map(|(which, ids)| ExactOut { which, ids }),
        revision: session.revision,
    })
}

// ---------------------------------------------------------------------------
// POST /api/reconcile/adjust
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct AdjustIn {
    #[serde(flatten)]
    statement: StatementIn,
    revision: String,
    against: String,
}

/// `POST /api/reconcile/adjust`.
pub(crate) async fn adjust(
    State(state): State<AppState>,
    payload: Result<Json<AdjustIn>, JsonRejection>,
) -> Result<Json<Written>, AppError> {
    let request = json_body(payload)?;
    compute(move || redacted(&state, adjusted(&state, &request))).await
}

fn adjusted(state: &AppState, request: &AdjustIn) -> Result<Written, AppError> {
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    let owed = is_owed(editor.journal(), &request.statement.account);
    let wanted = reconcile::Adjust {
        ask: request.statement.ask(),
        reopen: request.statement.reopen.clone(),
        statement: request.statement.typed(owed)?,
        ticked: request.statement.ticked(),
        revision: request.revision.clone(),
        against: request.against.clone(),
    };
    let entry = reconcile::adjust(editor, &wanted, books(state))?;
    let undo = save_change(state, &mut guard, named("Added", &entry))?;
    Ok(Written {
        generation: generation_of(&state.snapshot().etag).to_string(),
        index: None,
        edited: None,
        undo,
    })
}

// ---------------------------------------------------------------------------
// POST /api/reconcile/finish and /api/reconcile/remove
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FinishIn {
    #[serde(flatten)]
    statement: StatementIn,
    revision: String,
    #[serde(default = "yes")]
    mark_cleared: bool,
}

fn yes() -> bool {
    true
}

#[derive(Serialize)]
pub(crate) struct FinishBody {
    generation: String,
    account: String,
    commodity: String,
    date: String,
    statement: WireDec,
    ticked: usize,
    marked: usize,
    outstanding: usize,
    index: Option<u32>,
    undo: Option<Undoable>,
}

/// `POST /api/reconcile/finish`.
pub(crate) async fn finish(
    State(state): State<AppState>,
    payload: Result<Json<FinishIn>, JsonRejection>,
) -> Result<Json<FinishBody>, AppError> {
    let request = json_body(payload)?;
    compute(move || redacted(&state, finished(&state, &request))).await
}

fn finished(state: &AppState, request: &FinishIn) -> Result<FinishBody, AppError> {
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    has_come(
        &request.statement.date,
        &own_day(request.statement.today.as_ref())?,
    )?;
    let owed = is_owed(editor.journal(), &request.statement.account);
    let wanted = reconcile::Finish {
        ask: request.statement.ask(),
        reopen: request.statement.reopen.clone(),
        statement: request.statement.typed(owed)?,
        ticked: request.statement.ticked(),
        revision: request.revision.clone(),
        mark_cleared: request.mark_cleared,
    };
    let done = reconcile::finish(editor, &wanted, books(state))?;
    let what = format!(
        "Reconciled {} through {}",
        words::name(&done.account),
        words::date(&done.date)
    );
    let undo = save_change(state, &mut guard, what)?;
    // It is finished whether or not this works; a draft left behind is offered
    // again and nothing more.
    if let Some(file) = DraftFile::of(state)
        && let Err(error) = file.forget(|drafts| {
            drafts.finished(
                &done.account,
                &done.commodity,
                request.statement.reopen.as_deref(),
            )
        })
    {
        eprintln!("ledgeline: a finished reconciliation's draft stays ({error})");
    }
    let journal = Arc::clone(bound(&mut guard)?.journal());
    let index = Checkpoints::find(&journal)
        .all()
        .iter()
        .rfind(|one| {
            one.account.0 == done.account
                && one.commodity == done.commodity
                && one.date == done.date
        })
        .map(|one| journal.transactions[one.position].index.0);
    Ok(FinishBody {
        generation: generation_of(&state.snapshot().etag).to_string(),
        statement: printed(owed, done.statement)?.into(),
        account: done.account,
        commodity: done.commodity.0,
        date: done.date,
        ticked: done.ticked,
        marked: done.marked,
        outstanding: done.outstanding,
        index,
        undo,
    })
}

#[derive(Deserialize)]
pub(crate) struct RemoveIn {
    account: String,
    commodity: String,
    date: String,
}

/// What a write that has nothing else to say answers.
#[derive(Serialize)]
pub(crate) struct Written {
    generation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<Option<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edited: Option<serde_json::Value>,
    undo: Option<Undoable>,
}

/// `POST /api/reconcile/remove`.
pub(crate) async fn remove(
    State(state): State<AppState>,
    payload: Result<Json<RemoveIn>, JsonRejection>,
) -> Result<Json<Written>, AppError> {
    let request = json_body(payload)?;
    compute(move || redacted(&state, removed(&state, &request))).await
}

fn removed(state: &AppState, request: &RemoveIn) -> Result<Written, AppError> {
    let mut guard = lock_editor(state)?;
    let commodity = Commodity(request.commodity.clone());
    reconcile::remove(
        bound(&mut guard)?,
        &request.account,
        &commodity,
        &request.date,
        books(state),
    )?;
    let what = format!(
        "Removed the reconciliation of {} through {}",
        words::name(&request.account),
        words::date(&request.date)
    );
    let undo = save_change(state, &mut guard, what)?;
    Ok(Written {
        generation: generation_of(&state.snapshot().etag).to_string(),
        index: None,
        edited: None,
        undo,
    })
}

// ---------------------------------------------------------------------------
// POST /api/reconcile/check and /api/reconcile/absorb
// ---------------------------------------------------------------------------

/// `check` and `absorb`'s body: exactly one of the two.
#[derive(Deserialize)]
pub(crate) struct AbsorbIn {
    #[serde(default)]
    change: Option<ChangeIn>,
    #[serde(default)]
    entries: Option<Vec<EntryIn>>,
}

/// A change to the journal, in the shape the route that makes it takes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum ChangeIn {
    Add(Box<AddRequest>),
    Replace(Box<ReplaceIn>),
    Delete(EntryIn),
    Edits(Vec<BatchEditIn>),
}

#[derive(Deserialize)]
struct ReplaceIn {
    index: u32,
    fingerprint: String,
    transaction: AddRequest,
}

#[derive(Deserialize)]
struct EntryIn {
    index: u32,
    fingerprint: String,
}

/// What the body asks for, once it is known to be one thing.
enum Asked<'a> {
    Change(&'a ChangeIn),
    Entries(&'a [EntryIn]),
}

impl AbsorbIn {
    fn asked(&self) -> Result<Asked<'_>, AppError> {
        match (&self.change, &self.entries) {
            (Some(change), None) => Ok(Asked::Change(change)),
            (None, Some(entries)) if !entries.is_empty() => Ok(Asked::Entries(entries)),
            _ => Err(AppError::BadRequest(
                "send one change, or the entries to set aside".to_string(),
            )),
        }
    }
}

fn position_of(journal: &Journal, index: Tindex) -> Option<usize> {
    journal
        .transactions
        .iter()
        .position(|txn| txn.index == index)
}

/// A change made in memory.
struct Made {
    touched: Vec<Touched>,
    /// The one entry it is about, where it is now.
    index: Option<Tindex>,
    /// A batch's entries, where they are now.
    edited: Vec<Tindex>,
    /// For the undo.
    what: String,
}

/// Make `change` in `editor` as its own route would, without saving.
fn make(state: &AppState, editor: &mut JournalEditor, change: &ChangeIn) -> Result<Made, AppError> {
    let before = Arc::clone(editor.journal());
    let old = |index: Tindex| position_of(&before, index);
    match change {
        ChangeIn::Add(request) => {
            refuse_generated(request)?;
            let mut transaction = build_transaction(&before, request)?;
            if request.lots_as_sent() {
                transaction = settled(&before, None, &transaction)?;
            }
            let position = request.insert_position();
            let at = insertion_index(&before, &transaction, position);
            editor.add_transaction(&transaction, position)?;
            Ok(Made {
                touched: vec![Touched {
                    old: None,
                    new: Some(at),
                }],
                index: editor.journal().transactions.get(at).map(|txn| txn.index),
                edited: Vec::new(),
                what: named("Added", &transaction),
            })
        }
        ChangeIn::Replace(replace) => {
            refuse_generated(&replace.transaction)?;
            let index = current(editor, replace.index, &replace.fingerprint)?;
            let transaction = build_transaction(&before, &replace.transaction)?;
            if replace.transaction.lots_as_sent() {
                editor.replace_transaction_with_lots(index, &transaction)?;
            } else {
                editor.replace_transaction(index, &transaction)?;
            }
            let was = find_transaction(editor, replace.index).map(|txn| &txn.date);
            let redated = old(index).map(|at| &before.transactions[at].date) != was;
            moved(state, editor, &before, &[index], redated)
        }
        ChangeIn::Delete(entry) => {
            let index = current(editor, entry.index, &entry.fingerprint)?;
            let what = find_transaction(editor, entry.index).map(|txn| named("Deleted", txn));
            editor.delete_transaction(index)?;
            Ok(Made {
                touched: vec![Touched {
                    old: old(index),
                    new: None,
                }],
                index: None,
                edited: Vec::new(),
                what: what.unwrap_or_default(),
            })
        }
        ChangeIn::Edits(edits) => {
            if edits.is_empty() {
                return Err(AppError::BadRequest(
                    "a batch needs at least one edit".to_string(),
                ));
            }
            check_edits(edits)?;
            let indices = apply_edits(editor, edits)?;
            let redated = edits
                .iter()
                .flat_map(|edit| &edit.ops)
                .any(|op| matches!(op, EditOpIn::SetDate { .. } | EditOpIn::Replace { .. }));
            moved(state, editor, &before, &indices, redated)
        }
    }
}

/// What an edit in place of `indices` came to: put back in date order when one
/// got a new date and the user keeps their files so.
fn moved(
    state: &AppState,
    editor: &mut JournalEditor,
    before: &Journal,
    indices: &[Tindex],
    redated: bool,
) -> Result<Made, AppError> {
    let now = if redated {
        keep_sorted(state, editor, indices)
    } else {
        indices.to_vec()
    };
    let touched = indices
        .iter()
        .zip(&now)
        .map(|(&was, &is)| Touched {
            old: position_of(before, was),
            new: position_of(editor.journal(), is),
        })
        .collect();
    Ok(match (indices, now.as_slice()) {
        (&[was], &[is]) => Made {
            touched,
            index: Some(is),
            edited: now,
            what: describe(
                state,
                editor,
                before.transactions.iter().find(|txn| txn.index == was),
                is.0,
            ),
        },
        _ => Made {
            touched,
            index: None,
            what: counted(now.len(), "transaction", "changed"),
            edited: now,
        },
    })
}

fn entries(editor: &JournalEditor, entries: &[EntryIn]) -> Result<Vec<Tindex>, AppError> {
    entries
        .iter()
        .map(|entry| current(editor, entry.index, &entry.fingerprint))
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckBody {
    affected: Vec<AffectedOut>,
    can_set_aside: bool,
    why: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AffectedOut {
    account: String,
    commodity: String,
    date: String,
    statement_off: WireDec,
    book_off: WireDec,
    removed: bool,
    newest: bool,
}

/// `POST /api/reconcile/check`.
pub(crate) async fn check(
    State(state): State<AppState>,
    payload: Result<Json<AbsorbIn>, JsonRejection>,
) -> Result<Json<CheckBody>, AppError> {
    let request = json_body(payload)?;
    compute(move || redacted(&state, checked(&state, &request))).await
}

fn checked(state: &AppState, request: &AbsorbIn) -> Result<CheckBody, AppError> {
    let asked = request.asked()?;
    // Its own copy: nothing here is kept.
    let mut editor = {
        let mut guard = lock_editor(state)?;
        bound(&mut guard)?.clone()
    };
    let before = Arc::clone(editor.journal());
    if Checkpoints::find(&before).all().is_empty() {
        return Ok(CheckBody {
            affected: Vec::new(),
            can_set_aside: false,
            why: None,
        });
    }
    let (affected, outcome) = match asked {
        Asked::Change(change) => {
            let made = make(state, &mut editor, change)?;
            let affected = reconcile::affected(&before, editor.journal())?;
            if affected.is_empty() {
                return Ok(CheckBody {
                    affected: Vec::new(),
                    can_set_aside: false,
                    why: None,
                });
            }
            let settled = reconcile::settle(&mut editor, &before, &made.touched, books(state));
            (affected, settled)
        }
        Asked::Entries(wanted) => {
            let wanted = entries(&editor, wanted)?;
            let set = reconcile::set_aside(&mut editor, &wanted, books(state));
            let affected = reconcile::affected(&before, editor.journal())?;
            (affected, set)
        }
    };
    Ok(CheckBody {
        affected: affected
            .into_iter()
            .map(|one| AffectedOut {
                account: one.account,
                commodity: one.commodity.0,
                date: one.date,
                statement_off: one.statement.into(),
                book_off: one.book.into(),
                removed: one.removed,
                newest: one.newest,
            })
            .collect(),
        can_set_aside: outcome.is_ok(),
        why: outcome.err().map(|error| error.to_string()),
    })
}

/// `POST /api/reconcile/absorb`.
pub(crate) async fn absorb(
    State(state): State<AppState>,
    payload: Result<Json<AbsorbIn>, JsonRejection>,
) -> Result<Json<Written>, AppError> {
    let request = json_body(payload)?;
    compute(move || redacted(&state, absorbed(&state, &request))).await
}

fn absorbed(state: &AppState, request: &AbsorbIn) -> Result<Written, AppError> {
    let asked = request.asked()?;
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    // On a copy, handed over whole: a refusal leaves nothing behind.
    let mut scratch = editor.clone();
    let before = Arc::clone(scratch.journal());
    let (index, edited, what) = match asked {
        Asked::Change(change) => {
            let made = make(state, &mut scratch, change)?;
            reconcile::settle(&mut scratch, &before, &made.touched, books(state))?;
            (made.index, made.edited, made.what)
        }
        Asked::Entries(wanted) => {
            let wanted = entries(&scratch, wanted)?;
            reconcile::set_aside(&mut scratch, &wanted, books(state))?;
            match wanted[..] {
                [one] => {
                    let txn = find_transaction(&scratch, one.0);
                    (
                        Some(one),
                        Vec::new(),
                        txn.map(|txn| named("Set aside", txn)).unwrap_or_default(),
                    )
                }
                _ => (
                    None,
                    Vec::new(),
                    counted(wanted.len(), "transaction", "set aside"),
                ),
            }
        }
    };
    *editor = scratch;
    let undo = save_change(state, &mut guard, what)?;
    // Read back under the lock, as a batch's answer is.
    let fingerprints = bound(&mut guard)?
        .transaction_fingerprints(&edited)
        .iter()
        .map(|fingerprint| fingerprint.as_ref().map(Fingerprint::token))
        .collect();
    let snapshot = state.snapshot();
    let edited = (!edited.is_empty())
        .then(|| serde_json::to_value(edited_txns(&snapshot, &edited, fingerprints)))
        .transpose()
        .map_err(|error| AppError::Internal(format!("serializing the response failed: {error}")))?;
    Ok(Written {
        generation: generation_of(&snapshot.etag).to_string(),
        index: Some(index.map(|index| index.0)),
        edited,
        undo,
    })
}

// ---------------------------------------------------------------------------
// GET /api/reconcile/changed
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct ChangedQuery {
    account: Option<String>,
    commodity: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ChangedBody {
    generation: String,
    periods: Vec<ChangedPeriod>,
}

#[derive(Serialize)]
struct ChangedPeriod {
    account: String,
    commodity: String,
    date: String,
    index: u32,
    statement: Option<WireDec>,
    off: WireDec,
    likely: Vec<LikelyOut>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LikelyOut {
    index: u32,
    fingerprint: Option<String>,
    date: String,
    description: String,
    quantity: WireDec,
    uncleared: bool,
    like_index: Option<u32>,
    whole: bool,
}

/// `GET /api/reconcile/changed`.
pub(crate) async fn changed(
    State(state): State<AppState>,
    Query(query): Query<ChangedQuery>,
) -> Result<Json<ChangedBody>, AppError> {
    compute(move || changed_body(&state, &query)).await
}

fn changed_body(state: &AppState, query: &ChangedQuery) -> Result<ChangedBody, AppError> {
    let read = Read::of(state)?;
    let journal = read.journal();
    let checkpoints = Checkpoints::find(journal);
    let mut periods = Vec::new();
    for (at, period) in check_periods(journal, &checkpoints).iter().enumerate() {
        let closed = period.checkpoint;
        let asked = query
            .account
            .as_ref()
            .is_none_or(|account| *account == closed.account.0)
            && query
                .commodity
                .as_ref()
                .is_none_or(|commodity| *commodity == closed.commodity.0);
        let PeriodState::Off(off) = period.state else {
            continue;
        };
        if !asked || !period.changed_here {
            continue;
        }
        let owed = is_owed(journal, &closed.account.0);
        let causes = causes(journal, &checkpoints, at, off);
        let fingerprints = read.fingerprints(causes.iter().map(|cause| cause.position));
        periods.push(ChangedPeriod {
            account: closed.account.0.clone(),
            commodity: closed.commodity.0.clone(),
            date: closed.date.clone(),
            index: journal.transactions[closed.position].index.0,
            statement: closed
                .statement
                .map(|said| printed(owed, said))
                .transpose()?
                .map(WireDec::from),
            off: off.into(),
            likely: causes
                .into_iter()
                .map(|cause| {
                    let txn = &journal.transactions[cause.position];
                    LikelyOut {
                        index: txn.index.0,
                        fingerprint: fingerprints.get(&cause.position).cloned(),
                        date: effective_date(txn, &txn.postings[cause.posting]).to_string(),
                        description: txn.description.clone(),
                        quantity: cause.quantity.into(),
                        uncleared: cause.uncleared,
                        like_index: cause.like.map(|at| journal.transactions[at].index.0),
                        whole: cause.whole,
                    }
                })
                .collect(),
        });
    }
    Ok(ChangedBody {
        generation: read.generation(),
        periods,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suggested_date_is_the_end_of_last_month() {
        assert_eq!(last_month_end("2026-04-03"), "2026-03-31");
        assert_eq!(last_month_end("2026-03-31"), "2026-02-28");
        assert_eq!(last_month_end("2026-01-01"), "2025-12-31");
    }
}
