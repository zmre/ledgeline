//! The staging area: where a dropped statement lives between the upload and the
//! import.
//!
//! `POST /api/import/stage` converts an uploaded file to one canonical CSV. That
//! CSV then has to survive several round trips to the browser — score candidate
//! rules files, dry-run, confirm, commit — and every one of those steps needs it
//! **on disk**, because `hledger` reads files and not buffers. This module owns
//! that disk area and its lifetime.
//!
//! # A `StageId` is not a path, and cannot be turned into one
//!
//! Same discipline as [`RulesPath`](crate::rules::RulesPath), and for
//! the same reason: a handle a client supplies must never be *arithmetic* on a
//! filesystem location. So:
//!
//! * an id is 32 hex characters from the OS CSPRNG — not derived from the file
//!   name, the upload, a counter, or the clock;
//! * [`StageId::parse`] accepts that shape and nothing else, before any lookup;
//! * resolution is [`StageArea::get`], an **exact string match against a map
//!   this process built**. There is no `root.join(id)` in this module, and the
//!   directory a stage lives in is never handed out.
//!
//! A stage from a different server session is therefore unreachable twice over:
//! it is not in this area's map, and this area's root carries its own random
//! component so the two sessions do not even share a directory.
//!
//! # The directory, and why it is `0700`
//!
//! The OS temp dir is world-readable and shared with every other user on the
//! machine. A bank statement is exactly the sort of thing that must not be world
//! readable while it waits to be imported, so the session root is created with
//! mode `0700` and every stage below it inherits that.
//!
//! # When it goes
//!
//! The host calls [`StageArea::close`] as it ends: the desktop apps from the
//! event loop's last event, a headless server once it has stopped serving.
//! [`Drop`] does the same, but nothing may rely on it: quitting a desktop app
//! ends in `process::exit`, which runs no destructor. A process that was killed
//! leaves its root behind, and the next start removes it ([`sweep_abandoned`]).
//! See [`crate::session_dir`] for how that tells an abandoned root from a live
//! one.
//!
//! # Why a stage is materialised under the *destination's* name
//!
//! `hledger import` de-duplicates using a state file called `.latest.NAME`, kept
//! **next to the data file** and keyed to its name. A dry-run performed against
//! a temp copy called `data.csv` would consult `.latest.data.csv`, which never
//! exists — so it would report every row as new, and then the real import would
//! silently drop the back-dated ones. That is the failure mode
//! to guard against, and reporting it truthfully *before*
//! anything is written is the whole point of the dry-run.
//!
//! So [`Stage::materialize`] copies the canonical CSV into a run directory under
//! the file name the destination will have, and copies the destination
//! directory's own `.latest.NAME` in beside it. The dry-run then sees exactly
//! the dedup state the real import will see.
//!
//! A rules file with `dedup uid …` (hledger 2) keeps `.seen.NAME` instead: one
//! `DATE KEY` line per record ever imported from a file of that name. It is
//! carried the same way, verbatim, under its own (larger) cap.
//!
//! # `.latest.NAME` is not one date, and the copy is byte for byte
//!
//! It is the newest date hledger has imported **repeated once per record sharing
//! that date** — two records on the 22nd give
//!
//! ```text
//! 2026-05-22
//! 2026-05-22
//! ```
//!
//! and the repeat count is load-bearing. hledger skips every record older than
//! that date and then the first *n* records on it, so a file carrying one repeat
//! where hledger wrote two re-proposes a row that is already in the journal.
//! Nothing in this module parses, rewrites or truncates the file; it is copied
//! verbatim, and [`Latest`] exists so that a copy which cannot be made is
//! **reported** rather than skipped.
//!
//! # Every copy hledger reads is aligned to a rules file's `skip`
//!
//! [`Stage::data`] is the **canonical** CSV: header on line 1, no padding. It is
//! what the preview is of and what a user saves. It is *not* what hledger is
//! ever pointed at, because a rules file's `skip` was written against the raw
//! download and our conversion stripped the preamble out from under it — see
//! [`convert::align_to_skip`](crate::convert::align_to_skip), which
//! owns that whole argument.
//!
//! So both routes out of a stage take the `skip` of the rules file that copy
//! will be read with: [`Stage::materialize`] for an import, and
//! [`Stage::aligned`] for candidate scoring, where every candidate has a
//! different `skip` and therefore needs a different copy.

use super::audit_rows::RawRows;
use crate::convert::{self, SourceFormat, Tabular};
use crate::rules::RulesPath;
use crate::session_dir::{self, SessionDir, create_private_dir};
use crate::vault::{Vault, VaultPath};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// The largest upload accepted, enforced by an axum `DefaultBodyLimit` on the
/// stage route alone (never the global limit — every other route still takes
/// small JSON bodies).
///
/// Deliberately the same number as
/// [`convert::MAX_INPUT_BYTES`](crate::convert::MAX_INPUT_BYTES), so a
/// file that gets past the HTTP layer is one the converter will also accept. A
/// year of transactions from any real bank is a few hundred kilobytes; 16 MiB is
/// two orders of magnitude of headroom and still bounds what one request can
/// make this process hold.
pub use super::headless::MAX_UPLOAD_BYTES;

/// How many stages one session keeps, per [`Origin`]. Oldest-first eviction.
///
/// A cap rather than an unbounded map because every stage holds a file for the
/// life of the session, and a client that drops fifty statements without
/// importing any of them should not be able to fill the temp filesystem. Real
/// use has one live stage; a user comparing two exports has two.
const MAX_LIVE_STAGES: usize = 8;

/// The canonical converted CSV inside a stage directory. Internal — it is never
/// what hledger is pointed at, and never appears on the wire.
const DATA_FILE: &str = "data.csv";

/// The name [`Stage::aligned`] gives a per-`skip` copy, completed with the skip
/// itself. A fixed prefix and a number, so nothing a client sent reaches a file
/// name here either.
const ALIGNED_PREFIX: &str = "aligned-";

/// The most same-date records a `.latest.NAME` may describe before this module
/// stops believing it is one.
///
/// The file holds **one line per record on its date**, not one date — see the
/// module docs. A bound of "one date" is what the previous version of this
/// constant assumed, and at 1 KiB it tripped at 94 records on a single day,
/// which a business account reaches. Ten thousand is past anything a person
/// imports by hand.
const MAX_LATEST_RECORDS: u64 = 10_000;

/// One `YYYY-MM-DD` line, plus a byte of slack for CRLF. hledger writes no other
/// shape.
const LATEST_LINE_BYTES: u64 = 12;

/// The biggest `.latest.NAME` we will read: [`MAX_LATEST_RECORDS`] lines of
/// [`LATEST_LINE_BYTES`], a little under 120 KiB.
///
/// Bounded at all because this is a path an attacker could aim at something
/// enormous. A symlink is already refused on file type, but a plain file this
/// process is asked to read into memory is not, and the read has to be capped
/// somewhere. What changed is only *where*: high enough that no real state file
/// is refused, low enough that the refusal still means something.
const MAX_LATEST_BYTES: u64 = MAX_LATEST_RECORDS * LATEST_LINE_BYTES;

/// The prefix of the run directory for a dry-run (or a commit's preflight)
/// that should see the real dedup state. See [`Stage::run`].
pub const RUN_WITH_LATEST: &str = "with-latest";

/// The prefix of the run directory for the second, `.latest`-free dry-run
/// whose count difference is how many rows dedup would silently drop.
pub const RUN_BARE: &str = "bare";

/// The prefix of a rule-preview's run directory.
///
/// Every run — preview, dry-run, preflight — gets its OWN directory
/// ([`Stage::run`], [`Stage::preview_slot`]), because [`Stage::materialize`]
/// recreates the directory it is given, and runs on one stage overlap: a live
/// rule check is debounced but can still meet the next one, and the import
/// screen can ask for a fresh dry-run while the last is still in hledger. Two
/// runs sharing a directory delete each other's CSV out from under hledger,
/// which then reports the file "not found".
const RUN_RULE_PREVIEW: &str = "rule-preview";

/// An opaque handle to one staged upload.
///
/// The field is **private and there is no constructor from an arbitrary
/// string** — only [`StageId::parse`], which enforces the shape, and the
/// private mint. Holding one is not authority to read anything; it is only a key
/// that [`StageArea::get`] may or may not recognise.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StageId(String);

/// The number of hex characters in an id: 128 bits of CSPRNG output.
const ID_HEX_CHARS: usize = 32;

impl StageId {
    /// A fresh id, or `None` if the OS CSPRNG refused.
    ///
    /// A failure is propagated rather than papered over with a clock- or
    /// pid-derived fallback. Unlike the `ETag` prefix in `lib.rs` — where
    /// collisions merely cost a re-fetch — this value is the only thing standing
    /// between one browser tab's staged bank statement and another's, so a
    /// guessable id is a real weakening and refusing the upload is the honest
    /// answer.
    ///
    /// Public: Ledgeline's QuickBooks staging area (`QbStageArea`) mints its own ids the same
    /// way rather than growing a second CSPRNG-backed id scheme for one more
    /// staging area.
    pub fn mint() -> Option<Self> {
        let mut bytes = [0u8; ID_HEX_CHARS / 2];
        getrandom::fill(&mut bytes).ok()?;
        Some(Self(
            bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
    }

    /// The client's string as an id, or `None` if it is not the shape this
    /// module mints.
    ///
    /// Checked **before** any lookup and on shape alone, exactly like
    /// `rules_api::validate_id`: a handle that could not have come from
    /// [`mint`](Self::mint) never reaches the map, and the rejection tells the
    /// caller only what it already sent.
    pub fn parse(raw: &str) -> Option<Self> {
        let well_formed = raw.len() == ID_HEX_CHARS
            && raw
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        well_formed.then(|| Self(raw.to_string()))
    }

    /// The id as it goes on the wire.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One staged upload: a private directory holding the converted CSV.
#[derive(Debug)]
pub struct Stage {
    /// This stage's own directory, under the session root. **Never handed out** —
    /// no accessor returns it, and nothing derived from it reaches a response.
    dir: PathBuf,
    /// What the upload was detected as, for the stage response.
    format: SourceFormat,
    /// The name the upload ARRIVED under — see [`Stage::upload_name`].
    upload_name: String,
    /// Which statement of a multi-statement OFX this stage holds (zero-based),
    /// or `None` for a file with only one — see [`Stage::statement`].
    statement: Option<usize>,
    /// See [`Stage::as_of`].
    as_of: OnceLock<String>,
    /// Numbers run directories, so no two runs share one ([`Stage::run`],
    /// [`Stage::preview_slot`]).
    runs: AtomicU64,
    /// The rules file this stage's last dry run read, under the id the client
    /// named it by — see [`Stage::rules_token`].
    rules_in_play: Mutex<Option<(String, RulesPath)>>,
    /// What this stage's candidate cards were last ranked from and over — see
    /// [`Stage::cards`]. `None` for a stage no ranking has run for (a CSV
    /// Ledgeline wrote itself).
    cards: Mutex<Option<CardsInPlay>>,
    /// The upload's own lines, counted without its reader, to compare with
    /// what the rules file makes of them. See [`Stage::rows`].
    rows: OnceLock<RawRows>,
}

/// The candidate cards of one staged upload, as the last ranking left them:
/// enough to rank them again, and to tell whether that would be worth it.
#[derive(Debug, Clone)]
pub struct CardsInPlay {
    /// The converted statement the cards were scored against. Kept because
    /// scoring reads the parsed rows and the statement's own metadata, and the
    /// staged CSV alone has lost the second.
    pub data: Arc<Tabular>,
    /// The rules files the cards show, by id. The paths came from a scan, so
    /// they are already confined.
    pub files: Vec<(String, RulesPath)>,
}

impl Stage {
    /// Remember what this stage's candidate cards were just ranked from and
    /// over, replacing any earlier ranking.
    pub fn remember_cards(&self, cards: CardsInPlay) {
        *self.cards.lock().unwrap_or_else(PoisonError::into_inner) = Some(cards);
    }

    /// What the last ranking of this stage's candidate cards was ranked from
    /// and over, or `None` when none has run.
    pub fn cards(&self) -> Option<CardsInPlay> {
        self.cards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keep the count of the upload's own lines.
    pub fn count_rows(&self, rows: RawRows) {
        let _ = self.rows.set(rows);
    }

    /// The upload's own lines, or `None` for one whose lines aren't counted.
    pub fn rows(&self) -> Option<&RawRows> {
        self.rows.get()
    }

    /// Remember the rules file a dry run of this stage just read, so that
    /// [`rules_token`](Self::rules_token) can answer for it without a fresh
    /// directory scan. The path came from a scan, so it is already confined.
    pub fn remember_rules(&self, id: &str, rules: &RulesPath) {
        *self
            .rules_in_play
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((id.to_string(), rules.clone()));
    }

    /// The current [`RulesPath::in_play_token`] of the rules file the last
    /// dry run of this stage read, when that file is `id`; `None` when no dry
    /// run has read `id` here.
    pub fn rules_token(&self, id: &str) -> Option<String> {
        let held = self
            .rules_in_play
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        held.filter(|(held_id, _)| held_id == id)
            .map(|(_, rules)| rules.in_play_token())
    }

    /// The format this upload was detected as.
    pub fn format(&self) -> SourceFormat {
        self.format
    }

    /// The name this upload arrived under, and the only record of it.
    ///
    /// Three different names are in play and none of them substitutes for
    /// another: the file is *stored* as `data.csv`, it is *materialised* under
    /// the destination's name so `.latest.NAME` keys correctly, and it *arrived*
    /// as whatever the user dropped (`Statement Feb 2026.xlsx`). Only the last
    /// one answers "which file did this import come from", which is what
    /// [`super::pipeline::cli_argv`] renders as `--input`.
    ///
    /// Safe to put in a rendered command line without further checking: it comes
    /// from Ledgeline's filename header check (`import_api::bare_filename`), which has already refused directory
    /// separators, `..` and control characters.
    pub fn upload_name(&self) -> &str {
        &self.upload_name
    }

    /// Which statement of a multi-statement upload this stage converted
    /// (zero-based), or `None` when the upload held only one.
    ///
    /// Kept for the same reason as [`Stage::upload_name`]: `--input` alone no
    /// longer says which rows a `.qbo` holding three accounts imported, so the
    /// command line [`super::pipeline::cli_argv`] renders needs it too.
    pub fn statement(&self) -> Option<usize> {
        self.statement
    }

    /// The day the statement's own closing balance is of, when its format says.
    pub fn as_of(&self) -> Option<&str> {
        self.as_of.get().map(String::as_str)
    }

    /// Keep the day the statement gave for its balance.
    pub fn remember_as_of(&self, date: &str) {
        let _ = self.as_of.set(date.to_string());
    }

    /// A fresh run-directory name: one of this module's prefixes plus a
    /// per-stage counter, never a client string.
    fn fresh_slot(&self, prefix: &str) -> String {
        let n = self.runs.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}-{n}")
    }

    /// A fresh run-directory name for one rule preview.
    pub fn preview_slot(&self) -> String {
        self.fresh_slot(RUN_RULE_PREVIEW)
    }

    /// [`materialize`](Self::materialize) into a run directory of this run's
    /// own — `prefix` ([`RUN_WITH_LATEST`] or [`RUN_BARE`]) plus a fresh
    /// number — which is removed when the returned [`RunCopy`] is dropped.
    ///
    /// # Errors
    /// As [`materialize`](Self::materialize); the directory is removed then too.
    pub fn run(
        &self,
        prefix: &str,
        name: &str,
        latest_from: Option<(&dyn Vault, &VaultPath)>,
        skip: u32,
    ) -> std::io::Result<RunCopy<'_>> {
        let slot = self.fresh_slot(prefix);
        match self.materialize(&slot, name, latest_from, skip) {
            Ok(path) => Ok(RunCopy {
                stage: self,
                slot,
                path,
            }),
            Err(error) => {
                self.discard(&slot);
                Err(error)
            }
        }
    }

    /// Remove a run directory [`materialize`](Self::materialize) made. Best
    /// effort: the whole stage goes when it is evicted or the process exits.
    pub fn discard(&self, slot: &str) {
        if is_bare_name(slot) {
            let _ = std::fs::remove_dir_all(self.dir.join(slot));
        }
    }

    /// The **canonical** converted CSV: header on line 1, nothing prepended.
    ///
    /// This is the artifact — what the preview shows, what a commit writes to
    /// the user's destination, what `save-csv` keeps. Nothing hledger reads
    /// comes from here directly; see [`aligned`](Self::aligned) and
    /// [`materialize`](Self::materialize), which both apply the chosen rules
    /// file's `skip` alignment on the way past.
    pub fn data(&self) -> PathBuf {
        self.dir.join(DATA_FILE)
    }

    /// A copy of the CSV aligned to `skip`, for an invocation that reads the
    /// data and nothing else — candidate scoring's `hledger print`, which does
    /// not consult `.latest` and so needs no run directory.
    ///
    /// One file per distinct `skip`, kept inside the stage directory and
    /// therefore removed with it, because scoring runs each candidate's own
    /// rules file against this data and they do not agree on a `skip`. Handed
    /// back as [`data`](Self::data) itself when there is nothing to prepend, so
    /// the ordinary `skip 1` candidate costs no write at all.
    ///
    /// # Errors
    /// [`std::io::Error`] if the canonical CSV cannot be read or the aligned
    /// copy cannot be written.
    pub fn aligned(&self, skip: u32) -> std::io::Result<PathBuf> {
        if padding_lines(skip) == 0 {
            return Ok(self.data());
        }
        let path = self.dir.join(format!("{ALIGNED_PREFIX}{skip}.csv"));
        std::fs::write(&path, self.aligned_bytes(skip)?)?;
        Ok(path)
    }

    /// Place a copy of the CSV under `name` in the run directory `slot`, with
    /// the destination directory's `.latest.NAME` beside it, and return the path
    /// to that copy.
    ///
    /// `slot` is one of this module's own constants, never a client string.
    /// `name` is a bare file name — it comes from an already-validated relative
    /// `csvPath`, and is re-checked here so this function is safe on its own
    /// terms rather than on its caller's.
    ///
    /// `skip` is the `skip` of the rules file this copy will be imported with.
    /// The copy is **written, not `fs::copy`d**, precisely so the alignment
    /// cannot be forgotten by whoever adds the next caller: there is no route
    /// out of this module that hands hledger the unaligned bytes.
    ///
    /// The run directory is **recreated** each time: a stage is materialised
    /// again whenever the user changes the destination in the form, and a stale
    /// `.latest` from the previous destination would make the next dry-run
    /// report a dedup state that belongs to a different file.
    ///
    /// # Errors
    /// [`std::io::Error`] if the name is not a bare file name, if the copy
    /// fails, or — [`ErrorKind::InvalidData`](std::io::ErrorKind::InvalidData) —
    /// if `latest_from` holds a `.latest.NAME` that exists but cannot be
    /// carried. That last one is a refusal, not a fault: see [`Latest`].
    ///
    /// `latest_from` is the destination's directory **in the journal's vault**
    /// — the dedup state is read through it, never by path. The run directory
    /// itself is this process's own temp space and is written directly.
    pub fn materialize(
        &self,
        slot: &str,
        name: &str,
        latest_from: Option<(&dyn Vault, &VaultPath)>,
        skip: u32,
    ) -> std::io::Result<PathBuf> {
        if !is_bare_name(name) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a staged file name must be a single plain component",
            ));
        }
        let run = self.dir.join(slot);
        // `remove_dir_all` on a path that is not there is an error we want to
        // ignore; anything else surfaces from `create_private_dir` below.
        let _ = std::fs::remove_dir_all(&run);
        create_private_dir(&run)?;

        let staged = run.join(name);
        std::fs::write(&staged, self.aligned_bytes(skip)?)?;

        // `dedup uid`'s record of every key seen: carried like `.latest`, and
        // refused like it when it is there but unusable.
        match latest_from.map(|(vault, dir)| seen_state(vault, dir, name)) {
            None | Some(Latest::Absent) => {}
            Some(Latest::Present(bytes)) => std::fs::write(run.join(seen_name(name)), bytes)?,
            Some(Latest::Unusable(reason)) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("the import de-duplication state beside the destination {reason}"),
                ));
            }
        }
        match latest_from.map(|(vault, dir)| latest_state(vault, dir, name)) {
            None | Some(Latest::Absent) => {}
            // Verbatim, repeated same-date lines and all: the repeat count is
            // what hledger de-duplicates by.
            Some(Latest::Present(bytes)) => {
                std::fs::write(run.join(latest_name(name)), bytes)?;
            }
            // **Never silently skipped.** A run directory missing the dedup
            // state its destination has makes hledger propose every row as new,
            // and nothing downstream fails, so the only way that reaches a user
            // is as a plausible number. Callers refuse before they get here
            // ([`super::pipeline::refuse_unusable_dedup_state`]); this is the backstop
            // that makes forgetting to impossible, on the same principle as the
            // alignment above.
            Some(Latest::Unusable(reason)) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("the import de-duplication state beside the destination {reason}"),
                ));
            }
        }
        Ok(staged)
    }

    /// The canonical CSV's bytes with `skip`'s padding in front of them.
    ///
    /// Read as text rather than bytes because that is what `align_to_skip`
    /// takes, and it is sound here for a reason worth writing down: the only
    /// writer of this file is [`StageArea::put`], and the only thing it is ever
    /// given is `convert::to_csv` output, which is a `String`.
    ///
    /// # Errors
    /// The canonical CSV can't be read.
    pub fn aligned_bytes(&self, skip: u32) -> std::io::Result<Vec<u8>> {
        let csv = std::fs::read_to_string(self.data())?;
        Ok(convert::align_to_skip(&csv, skip).into_bytes())
    }
}

/// How many empty records `skip` calls for — the same
/// `skip.saturating_sub(1)` [`convert::align_to_skip`] applies, asked here only
/// so [`Stage::aligned`] can answer "nothing to do" without writing a file.
fn padding_lines(skip: u32) -> u32 {
    skip.saturating_sub(1)
}

/// What sits at `.latest.NAME` beside a destination.
///
/// Three states rather than an [`Option`], because two of them are **not the
/// same answer** and collapsing them is the bug this type exists to prevent:
///
/// * [`Absent`](Self::Absent) — hledger has never imported a file of this name.
///   There is no dedup state, nothing could be skipped, and the screen has
///   nothing to say. The ordinary first import.
/// * [`Present`](Self::Present) — hledger's state, to be copied verbatim.
/// * [`Unusable`](Self::Unusable) — the state **exists** and this process could
///   not carry it into a run directory. Read as "absent", which is what the code
///   this type replaced did, it makes hledger report every row as new: a wrong
///   answer that exits zero, with no error anywhere to notice it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Latest {
    Absent,
    Present(Vec<u8>),
    /// Why, as one of a closed set of phrases. Fixed strings, so nothing about
    /// the filesystem reaches a user-facing message through this.
    Unusable(&'static str),
}

/// The reason a `.latest.NAME` that is not a regular file is refused. A symlink
/// here is refused on its file type alone, without a second question being
/// asked about where it points.
const NOT_A_REGULAR_FILE: &str = "is not a regular file";

/// The reason an implausibly large `.latest.NAME` is refused. See
/// [`MAX_LATEST_BYTES`].
const IMPLAUSIBLY_LARGE: &str = "is far larger than any real de-duplication state";

/// The reason a `.latest.NAME` this process cannot open is refused.
const UNREADABLE: &str = "could not be read";

/// The dedup marker `hledger import` keeps next to a data file: the newest date
/// it has already imported from a file of that name.
///
/// The file repeats that date once per record sharing it (see the module docs),
/// and this returns the date alone — which is what
/// the dry run's skipped-rows report shows. The count of repeats is deliberately
/// **not** derived here: what a user is told is how many rows *this* statement
/// lost to dedup, which is measured by differencing two dry-runs and is a
/// different number from how many the marker has already consumed.
///
/// `None` when there is no usable state. Callers that must distinguish "nothing
/// there" from "there and unusable" ask [`latest_state`] instead.
pub fn latest_marker(vault: &dyn Vault, dir: &VaultPath, name: &str) -> Option<String> {
    let Latest::Present(bytes) = latest_state(vault, dir, name) else {
        return None;
    };
    let text = String::from_utf8(bytes).ok()?;
    let marker = text.split_whitespace().next()?;
    (!marker.is_empty()).then(|| marker.to_string())
}

/// `.latest.NAME`'s bytes in the vault directory `dir`, or why they are not
/// available.
///
/// [`Vault::stat`] never follows a link, so the file type is this file's own
/// rather than that of whatever a symlink points at; the read is capped at
/// [`MAX_LATEST_BYTES`] and refuses a link at the final component too.
pub fn latest_state(vault: &dyn Vault, dir: &VaultPath, name: &str) -> Latest {
    state_file(vault, dir, &latest_name(name), MAX_LATEST_BYTES)
}

/// [`latest_state`] for `dedup uid`'s `.seen.NAME`.
pub fn seen_state(vault: &dyn Vault, dir: &VaultPath, name: &str) -> Latest {
    state_file(vault, dir, &seen_name(name), MAX_SEEN_BYTES)
}

/// One of hledger's dedup state files in `dir`, read under `cap`.
fn state_file(vault: &dyn Vault, dir: &VaultPath, file: &str, cap: u64) -> Latest {
    let Ok(path) = dir.child(file) else {
        return Latest::Unusable(UNREADABLE);
    };
    match vault.stat(&path) {
        Ok(None) => Latest::Absent,
        Err(_) => Latest::Unusable(UNREADABLE),
        Ok(Some(entry)) if !entry.is_file() => Latest::Unusable(NOT_A_REGULAR_FILE),
        Ok(Some(entry)) if entry.size > cap => Latest::Unusable(IMPLAUSIBLY_LARGE),
        Ok(Some(_)) => match vault.read_pinned(&path, Some(cap)) {
            Ok((bytes, _)) => Latest::Present(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                Latest::Unusable(IMPLAUSIBLY_LARGE)
            }
            Err(error) if error.is_not_regular_file() => Latest::Unusable(NOT_A_REGULAR_FILE),
            Err(_) => Latest::Unusable(UNREADABLE),
        },
    }
}

/// The name hledger keys its import state by.
use super::headless::MAX_SEEN_BYTES;
pub use super::headless::{latest_name, seen_name};

/// Is `name` a single plain path component?
/// The CSV one [`Stage::run`] materialised, in a run directory no other run
/// shares. Dereferences to the file's path, for hledger; the directory goes
/// when this does.
pub struct RunCopy<'a> {
    stage: &'a Stage,
    slot: String,
    path: PathBuf,
}

impl std::ops::Deref for RunCopy<'_> {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for RunCopy<'_> {
    fn drop(&mut self) {
        self.stage.discard(&self.slot);
    }
}

fn is_bare_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !crate::text::has_ascii_control(name)
}

/// The per-session staging area. One per host (Ledgeline's `AppState`), shared by
/// every clone of it.
pub struct StageArea {
    /// The directory the session root is created under — the injected
    /// the host's temp folder (Ledgeline's `AppDirs::temp_dir`), so a sandboxed
    /// host stages into its own container rather than a shared `/tmp`. Asked for
    /// each root: books in a protected file have their own.
    temp_dir: Box<dyn Fn() -> PathBuf + Send + Sync>,
    inner: Mutex<Area>,
}

impl std::fmt::Debug for StageArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StageArea")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

/// The area's mutable half.
#[derive(Debug, Default)]
struct Area {
    /// Created lazily on the first upload, so a read-only server (and every
    /// oneshot test router) never makes a directory it will not use.
    root: Option<SessionDir>,
    /// Set by [`StageArea::close`]: a sync still running while the app quits
    /// must not stage a file after the root has been removed.
    closed: bool,
    /// Live stages, oldest first. A `Vec` rather than a map because it is capped
    /// at [`MAX_LIVE_STAGES`], so a linear scan is faster than hashing and the
    /// insertion order that eviction needs comes for free.
    stages: Vec<(StageId, Arc<Stage>, Origin)>,
}

/// Who staged a file, and so whose stages its arrival may evict.
///
/// Two pools under one cap each, because a bank sync stages one CSV per linked
/// account in a single burst: sharing one cap with uploads would let a sync of
/// nine accounts evict the statement a person is half-way through reviewing.
/// A sync's stages only ever push out older sync stages, and an upload's only
/// older uploads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A file a person dropped on the import screen.
    Upload,
    /// A CSV Ledgeline wrote itself (bank sync), imported without a screen.
    Headless,
}

impl Area {
    /// The session root, made on first use.
    fn session_root(&mut self, temp_dir: &dyn Fn() -> PathBuf) -> std::io::Result<PathBuf> {
        if let Some(root) = &self.root {
            return Ok(root.path().to_path_buf());
        }
        if self.closed {
            return Err(std::io::Error::other("the app is closing"));
        }
        let root = SessionDir::create(&temp_dir(), SESSION_PREFIX)?;
        let path = root.path().to_path_buf();
        self.root = Some(root);
        Ok(path)
    }
}

impl StageArea {
    /// An empty area whose session root will be created under `temp_dir` on
    /// the first upload. Nothing touches the filesystem until then.
    pub fn new(temp_dir: PathBuf) -> Self {
        Self::following(move || temp_dir.clone())
    }

    /// [`Self::new`] under whatever `temp_dir` answers when a session root is
    /// needed. A host whose answer changes calls [`Self::clear`] then.
    pub fn following(temp_dir: impl Fn() -> PathBuf + Send + Sync + 'static) -> Self {
        Self {
            temp_dir: Box::new(temp_dir),
            inner: Mutex::default(),
        }
    }

    /// Stage `csv` and hand back its handle.
    ///
    /// `upload_name` is the name the file arrived under — already validated as a
    /// bare file name by the caller — and is kept only to be reported back; see
    /// [`Stage::upload_name`]. Nothing on disk is named after it. `statement`
    /// likewise: which statement of a multi-statement upload `csv` holds, kept
    /// to be reported back; see [`Stage::statement`].
    ///
    /// # Errors
    /// [`std::io::Error`] if the session root, the stage directory or the CSV
    /// could not be written, or if the OS CSPRNG refused to mint an id.
    pub fn put(
        &self,
        csv: &str,
        format: SourceFormat,
        upload_name: &str,
        statement: Option<usize>,
    ) -> std::io::Result<(StageId, Arc<Stage>)> {
        self.put_from(Origin::Upload, csv, format, upload_name, statement)
    }

    /// [`StageArea::put`] for a CSV Ledgeline wrote itself: it lands in the
    /// [`Origin::Headless`] pool, so it can never evict an upload.
    ///
    /// # Errors
    /// As [`StageArea::put`].
    pub fn put_headless(
        &self,
        csv: &str,
        upload_name: &str,
    ) -> std::io::Result<(StageId, Arc<Stage>)> {
        self.put_from(Origin::Headless, csv, SourceFormat::Csv, upload_name, None)
    }

    fn put_from(
        &self,
        origin: Origin,
        csv: &str,
        format: SourceFormat,
        upload_name: &str,
        statement: Option<usize>,
    ) -> std::io::Result<(StageId, Arc<Stage>)> {
        let mut area = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let root = area.session_root(&*self.temp_dir)?;

        let id = StageId::mint().ok_or_else(|| {
            std::io::Error::other("the operating system's random source is unavailable")
        })?;
        let dir = root.join(id.as_str());
        create_private_dir(&dir)?;
        std::fs::write(dir.join(DATA_FILE), csv.as_bytes())?;

        let stage = Arc::new(Stage {
            dir,
            format,
            upload_name: upload_name.to_string(),
            statement,
            as_of: OnceLock::new(),
            runs: AtomicU64::new(0),
            rules_in_play: Mutex::new(None),
            cards: Mutex::new(None),
            rows: OnceLock::new(),
        });
        area.stages.push((id.clone(), Arc::clone(&stage), origin));
        // Evict from the front of this origin's own pool, so the stage a user
        // is actively working with — always the newest — is the last one to
        // go, and a burst of the other origin's stages never touches it.
        while area
            .stages
            .iter()
            .filter(|(_, _, of)| *of == origin)
            .count()
            > MAX_LIVE_STAGES
        {
            let Some(oldest) = area.stages.iter().position(|(_, _, of)| *of == origin) else {
                break;
            };
            let (_, evicted, _) = area.stages.remove(oldest);
            let _ = std::fs::remove_dir_all(&evicted.dir);
        }
        Ok((id, stage))
    }

    /// A fresh private directory under the session root, removed when the
    /// returned [`Scratch`] drops: where the Journal view's rule preview
    /// writes its temporary copies of a rules file. Its name is
    /// minted, never a client string.
    ///
    /// # Errors
    /// [`std::io::Error`] if the session root or the directory could not be
    /// made, or the OS CSPRNG refused.
    pub fn scratch(&self) -> std::io::Result<Scratch> {
        let root = self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .session_root(&*self.temp_dir)?;
        let id = StageId::mint().ok_or_else(|| {
            std::io::Error::other("the operating system's random source is unavailable")
        })?;
        let dir = root.join(format!("{SCRATCH_PREFIX}{}", id.as_str()));
        create_private_dir(&dir)?;
        Ok(Scratch(dir))
    }

    /// The stage `id` names, or `None`.
    ///
    /// This is the **only** id → stage resolution, by exact equality against a
    /// map this process built. See the module docs.
    pub fn get(&self, id: &StageId) -> Option<Arc<Stage>> {
        let area = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        area.stages
            .iter()
            .find(|(known, _, _)| known == id)
            .map(|(_, stage, _)| Arc::clone(stage))
    }

    /// Remove every stage, and the session root with them: the books they were
    /// for were closed. The next upload makes a new one.
    pub fn clear(&self) {
        let mut area = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        area.stages.clear();
        if let Some(root) = area.root.take() {
            root.remove();
        }
    }

    /// Remove the whole session root, and with it every stage. Nothing can be
    /// staged afterwards. For the end of the process; see the module docs.
    ///
    /// Best-effort: a failure here is not something a shutting-down process can
    /// act on, and the next start's [`sweep_abandoned`] tries again.
    pub fn close(&self) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.clear();
    }
}

impl Drop for StageArea {
    fn drop(&mut self) {
        self.close();
    }
}

/// Remove, in the background, the session roots in `temp_dir` whose process is
/// gone (it crashed or was killed). For an app that is starting.
pub fn sweep_abandoned(temp_dir: &Path) {
    session_dir::sweep_in_background(temp_dir, SESSION_PREFIX);
}

/// [`sweep_abandoned`], done when it returns, for somebody waiting for it.
/// Answers how many there were.
pub fn sweep_abandoned_now(temp_dir: &Path) -> usize {
    session_dir::sweep(temp_dir, SESSION_PREFIX)
}

/// A scratch directory [`StageArea::scratch`] made. Removed, best effort, on
/// drop; the session root goes with the process anyway.
#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    /// The directory.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        self.path()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The prefix of a [`Scratch`] directory's name, so it can never be mistaken
/// for a stage (whose names are bare ids).
const SCRATCH_PREFIX: &str = "scratch-";

/// What a session root's name starts with; 32 random hex digits follow.
///
/// The random part is what makes two servers in one process — which is exactly
/// what the integration tests build — unable to see each other's stages even
/// before the map lookup gets a chance to refuse.
const SESSION_PREFIX: &str = "ledgeline-stage-";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::LocalVault;

    /// An area under the OS temp dir — the desktop's `AppDirs::from_env`
    /// choice.
    fn area() -> StageArea {
        StageArea::new(std::env::temp_dir())
    }

    /// The shape gate in full. Anything that is not 32 lowercase hex characters
    /// must be refused before it can be looked up — including the spellings
    /// somebody probing for a path would try.
    #[test]
    fn only_a_minted_shape_parses_as_an_id() {
        let minted = StageId::mint().expect("the CSPRNG works");
        assert_eq!(
            StageId::parse(minted.as_str()).as_ref(),
            Some(&minted),
            "a minted id must round-trip"
        );

        for raw in [
            "",
            "../../etc/passwd",
            "0123456789abcdef0123456789abcde",   // 31
            "0123456789abcdef0123456789abcdef0", // 33
            "0123456789ABCDEF0123456789abcdef",  // upper case
            "0123456789abcdef0123456789abcdeg",  // not hex
            "0123456789abcdef0123456789abcd/f",
            "0123456789abcdef0123456789abcd.f",
        ] {
            assert!(StageId::parse(raw).is_none(), "{raw:?} must not parse");
        }
    }

    /// Two ids from one process must differ — the property the whole handle
    /// rests on.
    #[test]
    fn minted_ids_do_not_repeat() {
        let ids: std::collections::BTreeSet<String> = (0..64)
            .map(|_| {
                StageId::mint()
                    .expect("the CSPRNG works")
                    .as_str()
                    .to_string()
            })
            .collect();
        assert_eq!(ids.len(), 64);
    }

    /// A staged file lands in a private directory and reads back byte for byte.
    #[test]
    fn a_stage_holds_the_csv_it_was_given() {
        let area = area();
        let (id, stage) = area
            .put("a,b\n1,2\n", SourceFormat::Csv, "statement.xlsx", None)
            .expect("stage");
        assert_eq!(
            std::fs::read_to_string(stage.data()).expect("read back"),
            "a,b\n1,2\n"
        );
        assert_eq!(stage.format(), SourceFormat::Csv);
        assert!(area.get(&id).is_some(), "a fresh stage resolves");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(stage.data().parent().expect("parent"))
                .expect("stat")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700, "a stage directory must be private");
        }
    }

    /// A stage remembers the name the upload ARRIVED under, which is neither the
    /// name it is stored as (always `data.csv`) nor the name it will be saved as
    /// (the destination's). It is the only record of what the user actually
    /// dropped, and [`super::pipeline::cli_argv`] renders it as `--input`.
    #[test]
    fn a_stage_remembers_the_name_the_upload_arrived_under() {
        let area = area();
        let (_, stage) = area
            .put(
                "a\n1\n",
                SourceFormat::Xlsx,
                "Statement Feb 2026.xlsx",
                None,
            )
            .expect("stage");
        assert_eq!(stage.upload_name(), "Statement Feb 2026.xlsx");
        // Not the stored name, and not a name derived from the format.
        assert_ne!(stage.upload_name(), "data.csv");
    }

    /// What a desktop app does as it quits: the statement is off the disk while
    /// the area is still held elsewhere, and nothing can be staged after it.
    #[test]
    fn closing_removes_the_session_root_and_refuses_more() {
        let temp = tempfile::tempdir().expect("temp dir");
        let area = Arc::new(StageArea::new(temp.path().to_path_buf()));
        let held_by_the_server = Arc::clone(&area);
        let (id, _) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        let left = || std::fs::read_dir(temp.path()).expect("readable").count();
        assert_eq!(left(), 1);

        area.close();
        assert_eq!(left(), 0);
        assert!(held_by_the_server.get(&id).is_none());
        assert!(
            held_by_the_server
                .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
                .is_err()
        );
        assert!(held_by_the_server.scratch().is_err());
        assert_eq!(left(), 0);
        area.close();
    }

    /// The map is the only resolution: an id minted by a *different* area is a
    /// stranger, even though it is perfectly well-formed.
    #[test]
    fn one_areas_id_never_resolves_in_another() {
        let mine = area();
        let theirs = area();
        let (id, _) = theirs
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        assert!(mine.get(&id).is_none());
    }

    /// Two runs on one stage at once — the import screen asking for a fresh
    /// dry-run while the last is still in hledger — each keep their own copy:
    /// starting the second does not delete the first's CSV, and finishing one
    /// removes only its own directory.
    #[test]
    fn overlapping_runs_never_delete_each_others_csv() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");

        let first = stage
            .run(RUN_WITH_LATEST, "bank.csv", None, 1)
            .expect("first run");
        let second = stage
            .run(RUN_WITH_LATEST, "bank.csv", None, 1)
            .expect("second run");
        assert_ne!(first.parent(), second.parent());
        assert!(first.is_file(), "the second run kept the first's CSV");

        let second_dir = second.parent().expect("run dir").to_path_buf();
        drop(second);
        assert!(!second_dir.exists(), "a finished run removes its directory");
        assert!(first.is_file(), "and only its own");
    }

    /// Materialising names the copy after the destination and brings the
    /// destination's dedup marker with it — the whole reason this indirection
    /// exists.
    /// `dedup uid` keeps `.seen.NAME` beside the data file; a dry run that
    /// didn't carry it would propose every row hledger has already seen.
    #[test]
    fn materializing_carries_the_destinations_seen_keys() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        let dest = tempfile::tempdir().expect("dest dir");
        std::fs::write(dest.path().join(".seen.bank.csv"), "2026-02-05 a1\n").expect("seen");
        let vault = LocalVault::new(dest.path());
        let staged = stage
            .materialize(
                RUN_WITH_LATEST,
                "bank.csv",
                Some((&vault as &dyn Vault, &VaultPath::root())),
                1,
            )
            .expect("materialize");
        assert_eq!(
            std::fs::read_to_string(staged.parent().expect("run dir").join(".seen.bank.csv"))
                .expect("seen copied"),
            "2026-02-05 a1\n"
        );
        // There but unusable is refused, never read as "nothing seen".
        std::fs::remove_file(dest.path().join(".seen.bank.csv")).expect("rm");
        std::fs::create_dir(dest.path().join(".seen.bank.csv")).expect("a folder in its place");
        assert!(
            stage
                .materialize(
                    RUN_WITH_LATEST,
                    "bank.csv",
                    Some((&vault as &dyn Vault, &VaultPath::root())),
                    1,
                )
                .is_err()
        );
    }

    #[test]
    fn materializing_carries_the_destinations_latest_marker() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");

        let dest = std::env::temp_dir().join(format!(
            "ledgeline-stage-test-{}",
            StageId::mint().expect("csprng").as_str()
        ));
        std::fs::create_dir(&dest).expect("dest dir");
        std::fs::write(dest.join(".latest.bank.csv"), "2026-02-05\n").expect("marker");

        let staged = stage
            .materialize(
                RUN_WITH_LATEST,
                "bank.csv",
                Some((&LocalVault::new(&dest) as &dyn Vault, &VaultPath::root())),
                1,
            )
            .expect("materialize");
        assert_eq!(
            staged.file_name().and_then(|n| n.to_str()),
            Some("bank.csv")
        );
        assert_eq!(
            std::fs::read_to_string(staged.parent().expect("run dir").join(".latest.bank.csv"))
                .expect("marker copied"),
            "2026-02-05\n"
        );
        assert_eq!(
            latest_marker(&LocalVault::new(&dest), &VaultPath::root(), "bank.csv").as_deref(),
            Some("2026-02-05")
        );

        // The bare slot deliberately has no marker: the count difference between
        // the two runs is how we know what dedup would drop.
        let bare = stage
            .materialize(RUN_BARE, "bank.csv", None, 1)
            .expect("bare");
        assert!(
            !bare
                .parent()
                .expect("run dir")
                .join(".latest.bank.csv")
                .exists()
        );

        std::fs::remove_dir_all(&dest).ok();
    }

    /// A scratch directory to stand in for an import destination.
    fn scratch_destination() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ledgeline-stage-test-{}",
            StageId::mint().expect("csprng").as_str()
        ));
        std::fs::create_dir(&dir).expect("dest dir");
        dir
    }

    /// **A `.latest.NAME` is carried byte for byte, repeats and all.**
    ///
    /// The file holds one line per already-imported record on its date and
    /// hledger skips exactly that many, so a copy that normalised the text —
    /// collapsed the repeats, rewrote the line endings, added a trailing newline
    /// — would change which rows the dry-run calls new. Verbatim is the only
    /// correct answer, and it is asserted against the three spellings hledger
    /// and an editor between them can produce.
    #[test]
    fn a_multi_line_latest_marker_is_copied_verbatim() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        let dest = scratch_destination();

        for original in [
            "2026-05-22\n2026-05-22\n",
            "2026-05-22\r\n2026-05-22\r\n",
            "2026-05-22\n2026-05-22",
            "2026-05-22\n2026-05-22\n\n",
        ] {
            std::fs::write(dest.join(".latest.bank.csv"), original).expect("marker");
            let staged = stage
                .materialize(
                    RUN_WITH_LATEST,
                    "bank.csv",
                    Some((&LocalVault::new(&dest) as &dyn Vault, &VaultPath::root())),
                    1,
                )
                .expect("materialize");
            let carried =
                std::fs::read_to_string(staged.parent().expect("run dir").join(".latest.bank.csv"))
                    .expect("marker copied");
            assert_eq!(carried, original, "the dedup state must not be rewritten");
            // The date the UI reports is still just the date.
            assert_eq!(
                latest_marker(&LocalVault::new(&dest), &VaultPath::root(), "bank.csv").as_deref(),
                Some("2026-05-22")
            );
        }

        std::fs::remove_dir_all(&dest).ok();
    }

    /// A state file for a genuinely busy day is carried, and the cap is nowhere
    /// near it.
    ///
    /// The bound this replaced was 1 KiB, on the false premise that the file
    /// holds one date; it tripped at 94 records sharing a date, which a business
    /// account reaches, and dropped the whole file without a word.
    #[test]
    fn a_state_file_for_thousands_of_same_day_records_is_still_carried() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        let dest = scratch_destination();

        let busy = "2026-05-22\n".repeat(5_000);
        assert!(busy.len() > 1024, "the old cap would have refused this");
        std::fs::write(dest.join(".latest.bank.csv"), &busy).expect("marker");

        let staged = stage
            .materialize(
                RUN_WITH_LATEST,
                "bank.csv",
                Some((&LocalVault::new(&dest) as &dyn Vault, &VaultPath::root())),
                1,
            )
            .expect("materialize");
        assert_eq!(
            std::fs::read_to_string(staged.parent().expect("run dir").join(".latest.bank.csv"))
                .expect("marker copied"),
            busy
        );

        std::fs::remove_dir_all(&dest).ok();
    }

    /// **"There is no dedup state" and "there is one and I cannot read it" are
    /// different answers**, and this is the test that keeps them apart.
    ///
    /// Collapsing them — which an `Option` return did — makes an import run with
    /// no dedup state at all and report every row as new, with nothing anywhere
    /// that failed.
    #[test]
    fn a_latest_that_is_there_but_unusable_is_not_reported_as_absent() {
        let dest = scratch_destination();
        assert_eq!(
            latest_state(&LocalVault::new(&dest), &VaultPath::root(), "bank.csv"),
            Latest::Absent,
            "no file is the ordinary first import"
        );

        std::fs::write(dest.join(".latest.bank.csv"), "2026-05-22\n").expect("marker");
        assert_eq!(
            latest_state(&LocalVault::new(&dest), &VaultPath::root(), "bank.csv"),
            Latest::Present(b"2026-05-22\n".to_vec())
        );

        // Implausibly large: a real one is eleven bytes per already-imported
        // record on one date, so this is not a state file.
        std::fs::write(
            dest.join(".latest.bank.csv"),
            "x".repeat(usize::try_from(MAX_LATEST_BYTES).expect("fits") + 1),
        )
        .expect("marker");
        assert_eq!(
            latest_state(&LocalVault::new(&dest), &VaultPath::root(), "bank.csv"),
            Latest::Unusable(IMPLAUSIBLY_LARGE)
        );

        // Not a regular file. Refused on file type alone, and loudly.
        std::fs::remove_file(dest.join(".latest.bank.csv")).expect("remove");
        std::fs::create_dir(dest.join(".latest.bank.csv")).expect("a directory in its place");
        assert_eq!(
            latest_state(&LocalVault::new(&dest), &VaultPath::root(), "bank.csv"),
            Latest::Unusable(NOT_A_REGULAR_FILE)
        );
        assert_eq!(
            latest_marker(&LocalVault::new(&dest), &VaultPath::root(), "bank.csv"),
            None,
            "the marker string is for display and has nothing to show here"
        );

        std::fs::remove_dir_all(&dest).ok();
    }

    /// Materialising **refuses** unusable dedup state rather than running
    /// without it — the backstop that makes the caller's check impossible to
    /// forget.
    #[test]
    fn materializing_refuses_to_drop_unusable_dedup_state() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        let dest = scratch_destination();
        std::fs::create_dir(dest.join(".latest.bank.csv")).expect("not a regular file");

        let error = stage
            .materialize(
                RUN_WITH_LATEST,
                "bank.csv",
                Some((&LocalVault::new(&dest) as &dyn Vault, &VaultPath::root())),
                1,
            )
            .expect_err("an unusable marker must not be silently skipped");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);

        // The `.latest`-free run is unaffected: it is *meant* to have none, and
        // it never looks at the destination.
        assert!(
            stage.materialize(RUN_BARE, "bank.csv", None, 1).is_ok(),
            "the bare run has no destination to read"
        );

        std::fs::remove_dir_all(&dest).ok();
    }

    /// A name with a separator in it must never reach the filesystem, whatever
    /// the caller believed it had already checked.
    #[test]
    fn materializing_refuses_anything_but_a_bare_name() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        for name in ["../escape.csv", "sub/bank.csv", "", ".", "..", "a\u{0}.csv"] {
            assert!(
                stage.materialize(RUN_WITH_LATEST, name, None, 1).is_err(),
                "{name:?} must be refused"
            );
        }
    }

    /// Everything hledger is pointed at carries the padding its rules file's
    /// `skip` needs — and the canonical CSV never does.
    ///
    /// The bug this closes is silent: a genuine `skip 3` against an unpadded
    /// converted CSV imports the file's *tail* — zero transactions on a short
    /// statement — and **exits 0**, so a copy that forgot the alignment looks
    /// exactly like a statement with less in it than the user thought.
    /// `convert::align_to_skip` owns the padding's shape; what is asserted here
    /// is that both routes out of a stage go through it.
    #[test]
    fn every_copy_hledger_reads_is_aligned_and_the_canonical_one_is_not() {
        let area = area();
        let csv = "Date,Description,Amount\n2026-01-05,A,-1.00\n";
        let (_, stage) = area
            .put(csv, SourceFormat::Csv, "bank.csv", None)
            .expect("stage");

        assert_eq!(
            std::fs::read_to_string(stage.data()).expect("canonical"),
            csv,
            "the artifact the user saves keeps the header on line 1"
        );

        let staged = stage
            .materialize(RUN_WITH_LATEST, "bank.csv", None, 3)
            .expect("materialize");
        assert_eq!(
            std::fs::read_to_string(&staged).expect("materialized"),
            format!(",,\n,,\n{csv}")
        );

        let scored = stage.aligned(3).expect("aligned copy");
        assert_eq!(
            std::fs::read_to_string(&scored).expect("aligned"),
            format!(",,\n,,\n{csv}")
        );
        assert_ne!(
            scored,
            stage.data(),
            "a padded copy is not the canonical file"
        );

        // The ordinary rules file needs nothing, so it is handed the canonical
        // file itself rather than a byte-identical duplicate of it.
        assert_eq!(stage.aligned(1).expect("skip 1"), stage.data());
        assert_eq!(stage.aligned(0).expect("skip 0"), stage.data());
    }

    /// A bank sync's burst of stages never evicts the upload a person is
    /// reviewing: each origin is capped, and evicted, in its own pool.
    #[test]
    fn a_sync_burst_does_not_evict_an_upload() {
        let area = area();
        let upload = area
            .put("a\n1\n", SourceFormat::Csv, "statement.csv", None)
            .expect("stage")
            .0;
        let synced: Vec<StageId> = (0..=MAX_LIVE_STAGES)
            .map(|n| {
                area.put_headless(&format!("a\n{n}\n"), "sync.csv")
                    .expect("stage")
                    .0
            })
            .collect();
        assert!(
            area.get(&upload).is_some(),
            "the upload must survive a sync"
        );
        assert!(
            area.get(&synced[0]).is_none(),
            "the oldest sync stage is evicted"
        );
        assert!(area.get(&synced[MAX_LIVE_STAGES]).is_some());
    }

    /// The cap bounds what one session can hold, and evicts the oldest.
    #[test]
    fn the_oldest_stage_is_evicted_past_the_cap() {
        let area = area();
        let ids: Vec<StageId> = (0..=MAX_LIVE_STAGES)
            .map(|n| {
                area.put(&format!("a\n{n}\n"), SourceFormat::Csv, "bank.csv", None)
                    .expect("stage")
                    .0
            })
            .collect();
        assert!(area.get(&ids[0]).is_none(), "the oldest must be evicted");
        assert!(
            area.get(&ids[MAX_LIVE_STAGES]).is_some(),
            "the newest survives"
        );
    }

    /// Dropping the area takes the whole session root with it.
    #[test]
    fn dropping_the_area_removes_every_stage() {
        let area = area();
        let (_, stage) = area
            .put("a\n1\n", SourceFormat::Csv, "bank.csv", None)
            .expect("stage");
        let root = stage
            .data()
            .parent()
            .and_then(Path::parent)
            .expect("session root")
            .to_path_buf();
        assert!(root.exists());
        drop(area);
        assert!(!root.exists(), "the session root must not outlive the area");
    }
}
