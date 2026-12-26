//! Finding the `*.rules` files a journal's own directory tree contains
//! (Imports, step 5) — and deciding, once, which files the imports feature is
//! ever allowed to touch. Step 6 adds [`Discovery::preview`], which reads the
//! first few rows of the *data* file a rules file describes.
//!
//! Steps 2-4 built a model that can rewrite a rules file without disturbing a
//! byte it was not asked to change. This module answers the question that comes
//! before that one: *which* files. It is the most security-sensitive part of the
//! feature, because the set it returns is exactly the set a later `PUT` endpoint
//! may overwrite. Everything below is a guard, and each one is load-bearing.
//!
//! # The root is the journal's own directory, and it is not a new decision
//!
//! The scan root is the main journal file's own directory in its vault
//! ([`crate::vault`]) — the *same* root `include` is confined to. Containment is tested with the *same* function, [`crate::parse::confine`].
//! That is deliberate: it means the rules surface can never reach a file the
//! journal itself could not have included, and there is no second, hand-rolled
//! traversal check to get fixed in one place and not the other.
//!
//! # The walk itself is [`crate::dirscan`]
//!
//! `projections::discovery` asks the same question of the same tree, and used
//! to answer it with a second copy of this module's walk — same budgets, same
//! order of checks, same warning strings, kept in step by hand. It is one copy
//! now. Everything the next few sections argue about — the symlink refusal, the
//! hidden-entry skip, the entry and warning budgets, the never-echo-a-path rule
//! — is implemented there and parameterised by [`ScanSpec`]; what stays here is
//! what makes a *rules* scan a rules scan: which names it lists, how many, how
//! deep, and the summary [`describe`] builds for each file it admits.
//!
//! # Stricter than `include`: symlinks are refused outright
//!
//! `admit_include` *resolves* a symlink and admits it if it lands inside the
//! root. This scan **skips every symlink**, file or directory, and says so in a
//! warning. The divergence is intentional. A directory walk that follows links
//! has to contend with cycles, with a link that re-enters the tree at a
//! different depth, and with a link whose target is swapped between the walk and
//! the write. Refusing links removes all three at once, and costs nothing real:
//! a rules file reached only through a symlink is not a rules file this feature
//! needs to offer to edit. An `include` has no such luxury — the user wrote the
//! path and expects it followed.
//!
//! # Never echo a resolved path
//!
//! Every warning names a path **relative to the scan root**, and every id is a
//! relative path. No absolute path, and no part of the root, appears in any
//! string this module produces. `parse.rs` already documents why for `include`
//! diagnostics; here it matters more, because a later HTTP layer surfaces these
//! strings verbatim in a user-facing dialog, and a dialog is a fine oracle for
//! "does `/Users/someone/…` exist". [`Discovery::root_label`] exists so a GUI can
//! still write a heading without ever being handed the path.
//!
//! # Ids are strings, and resolution is string equality
//!
//! [`DiscoveredRules::id`] is the forward-slash-separated relative path, and it
//! is the *only* handle a client ever gets. [`Discovery::resolve`] matches it by
//! **exact string equality** against a freshly scanned set; `root.join(id)`
//! appears nowhere in this crate, and must not. Two consequences follow, and
//! both are deliberate:
//!
//! - On a case-insensitive filesystem, asking for `Checking.rules` when the file
//!   is `checking.rules` **misses**. Case-folding the lookup would mean deciding
//!   which spellings name the same file, which is path arithmetic wearing a
//!   different hat.
//! - An id whose components are not all plain, UTF-8 names cannot be produced by
//!   a scan at all, so `../escape.rules` and `/etc/passwd` cannot match anything
//!   — not because they are filtered, but because nothing like them is ever in
//!   the set.
//!
//! # Infallible, like the parser
//!
//! [`discover`] returns a [`Discovery`] and never an error, for the same reason
//! [`super::RulesDoc::parse`] does: showing the user what is there is the whole
//! point of the screen, and one unreadable directory is not a reason to show
//! nothing. An unreadable directory, a symlink, a non-regular file, a too-large
//! file and a non-UTF-8 file each become a warning; the last two are still
//! **listed**, with `parsed: false`, because a file the user can see and cannot
//! edit is a better answer than a file that silently is not there.
//!
//! # Step 6: the CSV column preview
//!
//! A rules file addresses CSV columns by number (`%3`, `fields date, …`), so a
//! mapping screen that shows a bare `%3` is asking the user to go and open the
//! CSV themselves. [`Discovery::preview`] reads the first few rows of the data
//! file so the screen can say `Col 3  "GROCERY STORE"` instead.
//!
//! That means following a path *out of a file's contents*, which is a new kind
//! of reach for this module, so it is built to be refusable at every step:
//!
//! - **It cannot start anywhere else.** The only entry point takes a
//!   [`DiscoveredRules`] id, so the rules file is one this scan already admitted
//!   and the data file is resolved relative to *its* directory, inside the same
//!   root, tested with the same [`crate::parse::confine`].
//! - **A refusal is a value, not an error.** [`PreviewUnavailable`] names why,
//!   so the GUI can explain it, and *nothing is read* on any of those paths.
//! - **`source ... | CMD` is never run.** See [`PreviewUnavailable::SourceIsCommand`].
//! - **Every bound is on the read itself**, not on a trim afterwards:
//!   [`MAX_PREVIEW_BYTES`] through [`Read::take`], [`MAX_PREVIEW_ROWS`] through
//!   the record iterator, [`MAX_PREVIEW_COLUMNS`] and [`MAX_CELL_CHARS`] per
//!   record.
//! - **No path is disclosed.** [`Preview::data_label`] is a file *name*; no field
//!   and no reason carries a directory. Same rule, and same reason, as the
//!   warnings above.

use crate::dirscan::{self, ScanSpec};
use crate::edit::Fingerprint;
use crate::parse;
use crate::rules::{
    Item, ItemKind, OpaqueReason, RulesDoc, Separator, SourceSetting, Warning, sanitize_display,
};
use crate::vault::{Entry, EntryKind, FileIdentity, LocalVault, Vault, VaultError, VaultPath};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Budgets
// ---------------------------------------------------------------------------

/// How far below the scan root the walk descends. The root itself is depth 0.
///
/// Real journal layouts nest `import/2026/` — two levels — and the deepest
/// plausible convention (`import/bank/checking/2026/statements/`) is five. Eight
/// is generous enough that no honest layout notices it and small enough that a
/// pathological tree cannot use depth alone to make the walk expensive.
const MAX_RULES_DEPTH: usize = 8;

/// How many rules files are RETURNED. One rules file per account is the norm, so
/// a household journal has a handful and a heavily automated one has dozens;
/// 200 is past any real corpus and still a list a GUI can render at once.
const MAX_RULES_FILES: usize = 200;

/// The largest rules file that is read. Real ones are 2-8 KB; a megabyte is
/// three orders of magnitude past that, so anything larger is a mis-named file
/// (or a deliberate one), and reading it into memory to hash and parse buys
/// nothing. Over-size files are still listed — see [`DiscoveredRules::parsed`].
const MAX_RULES_BYTES: u64 = 1 << 20;

/// Directory names never descended into. These are the ones that are routinely
/// enormous and never hold a user's import rules; skipping them is a
/// *performance* courtesy, not a security control — the shared scan's entry
/// budget is the control. Every directory whose name starts with `.` is skipped
/// too, which is what keeps `.git` out.
///
/// Stated here rather than shared with `projections::discovery`, which is why
/// [`ScanSpec::skip_dirs`] is a field and not a constant: the two scans are
/// free to disagree about what is worth skipping, and one list for both would
/// make one of them wrong quietly.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "vendor",
    "dist",
    "build",
    "__pycache__",
];

/// How much of a **data** file [`Discovery::preview`] reads. Bank CSVs are
/// routinely tens of megabytes and a year of transactions is nobody's column
/// header; 64 KiB is hundreds of records, which is three orders of magnitude
/// more than the handful actually shown.
///
/// Unlike [`MAX_RULES_BYTES`] this is **not** a refusal. A large CSV is the
/// normal case, not a suspicious one, so the read is capped and the preview says
/// [`Preview::truncated`] rather than declining to help.
const MAX_PREVIEW_BYTES: u64 = 64 * 1024;

/// How many sample records a preview returns. The screen shows "what is in
/// column 3", and three examples answer that — a fourth adds no information and
/// costs a row of vertical space next to the mapping controls.
const MAX_PREVIEW_ROWS: usize = 3;

/// How many columns of each record survive. hledger's own field vocabulary runs
/// out long before 64, and a record with more columns than this is a file the
/// mapping UI cannot usefully lay out anyway. It bounds the response against a
/// single 64 KiB line of commas, which is 32,768 columns.
const MAX_PREVIEW_COLUMNS: usize = 64;

/// How long one previewed cell may be, in `char`s. Wide enough for a real bank
/// description (which run to about 80), short enough that 64 of them cannot make
/// one response large. See [`sanitize_display`] for the rest of the treatment
/// these strings get before they reach a GUI.
const MAX_CELL_CHARS: usize = 120;

/// How many directory entries a `source` **glob** examines.
///
/// The same discipline as the scan's own entry budget, at the scale this needs:
/// a glob is matched inside exactly one directory with no descent, so the only
/// way it can be expensive is a directory with a great many names. Far smaller
/// than the scan's budget because the answer here is a single file, not a
/// listing.
const MAX_GLOB_CANDIDATES: usize = 2_000;

/// [`DiscoveredRules::revision`] for a file whose bytes were never read, so no
/// [`Fingerprint`] could be taken.
///
/// It is not a fingerprint token (those are always `LEN-HASH` in hex), so it can
/// never compare equal to one. A write path must gate on
/// [`DiscoveredRules::parsed`] rather than on this string: a file this module
/// declined to read is a file it will not claim to know the contents of.
const UNREAD_REVISION: &str = "unread";

// Why `parse.rs`'s MAX_INCLUDE_DEPTH / MAX_INCLUDE_FILES are NOT reused by the
// two above (or by the shared scan's entry budget), said out loud so the next
// reader does not "unify" the two sets:
//
// those bound recursion and fan-out through a graph the *journal author* wrote.
// Every edge is a deliberate directive, the work per edge is a full parse, and
// exceeding the budget is an error that refuses the journal outright. A
// directory walk is a different shape of work — the edges are whatever happens
// to be on disk, the per-entry cost is one `stat`, and exceeding the budget is
// not an error at all but a truncated list. Sharing one number would force one
// of the two to be wrong.

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A file in the journal's vault that a [`Discovery`] produced.
///
/// The fields are private and there is **no public constructor**, so "you may
/// only write to a file discovery returned" is enforced by the type system
/// rather than by code review. A later write path takes a `&RulesPath`, and the
/// only way to hold one is to have scanned.
#[derive(Debug, Clone)]
pub struct RulesPath {
    vault: Arc<dyn Vault>,
    path: VaultPath,
    /// [`Vault::key`] of `path`, computed once.
    key: PathBuf,
}

impl PartialEq for RulesPath {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && std::ptr::addr_eq(Arc::as_ptr(&self.vault), Arc::as_ptr(&other.vault))
    }
}

impl Eq for RulesPath {}

impl RulesPath {
    fn new(vault: &Arc<dyn Vault>, path: VaultPath) -> Self {
        Self {
            key: vault.key(&path),
            vault: Arc::clone(vault),
            path,
        }
    }

    /// The file's key ([`Vault::key`]): on the desktop its real, absolute path,
    /// and for any other vault an identifier that must never be opened. It is
    /// what the parsed journal records for the file, so this is what to compare
    /// against `Journal::source_files`.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.key
    }

    /// The vault the file is in, for the one caller that has to open it.
    #[must_use]
    pub fn vault(&self) -> &Arc<dyn Vault> {
        &self.vault
    }

    /// Where the file is in [`Self::vault`].
    #[must_use]
    pub fn vault_path(&self) -> &VaultPath {
        &self.path
    }

    /// A real filesystem path for the file, when the vault has one — what
    /// `hledger --rules-file` is handed.
    #[must_use]
    pub fn local_path(&self) -> Option<PathBuf> {
        self.vault.local_path(&self.path)
    }

    /// The file's text under the scan's own size cap — see [`read_text`].
    #[must_use]
    pub fn read_text(&self) -> Option<String> {
        read_text(&*self.vault, &self.path)
    }

    /// A token that changes whenever anything hledger reads for this rules
    /// file changes: its own bytes, and the bytes of every rules file it
    /// `include`s, followed transitively.
    ///
    /// Content only, never an mtime: a file rewritten with the same bytes is
    /// not a change, and an edit made within one mtime tick still is. An
    /// include that cannot be read (missing, too large, outside the vault)
    /// counts as "absent" under its name, so creating it later changes the
    /// token too. Opaque; compare for equality only.
    #[must_use]
    pub fn in_play_token(&self) -> String {
        let mut seen: Vec<VaultPath> = Vec::new();
        let mut pending = vec![self.path.clone()];
        let mut digest: Vec<u8> = Vec::new();
        while let Some(path) = pending.pop() {
            if seen.contains(&path) || seen.len() >= MAX_INCLUDES_FOLLOWED {
                continue;
            }
            digest.extend_from_slice(path.as_str().as_bytes());
            digest.push(0);
            match read_capped(&*self.vault, &path) {
                Ok(bytes) => {
                    digest.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                    digest.extend_from_slice(&bytes);
                    let dir = path.parent().unwrap_or_else(VaultPath::root);
                    let text = String::from_utf8_lossy(&bytes);
                    let doc = RulesDoc::parse(&text);
                    // Reversed onto a stack, so files are visited in the
                    // order the includes are written.
                    for item in doc.items().iter().rev() {
                        if let ItemKind::Include(include) = &item.kind
                            && let Ok(next) = dir.join(include.target.trim())
                        {
                            pending.push(next);
                        }
                    }
                }
                Err(_) => digest.extend_from_slice(b"\xffabsent"),
            }
            seen.push(path);
        }
        Fingerprint::of_bytes(&digest).token()
    }
}

/// How many files [`RulesPath::in_play_token`] reads at most, the chosen one
/// included: a bound on an include cycle or a runaway chain, far above any
/// real rules setup.
const MAX_INCLUDES_FOLLOWED: usize = 64;

/// One `*.rules` file found in the journal's directory tree, plus the summary a
/// list view renders without opening it.
#[derive(Debug, Clone)]
pub struct DiscoveredRules {
    /// The relative path from the scan root, forward-slash separated. This IS
    /// the id — see the module docs on why resolution is string equality.
    pub id: String,
    /// Display name: the file name with a trailing `.csv.rules` / `.rules`
    /// stripped, so `checking.csv.rules` shows as `checking`. Display only; the
    /// id is what identifies the file.
    pub label: String,
    /// The file's size as of the scan's `stat`.
    pub size_bytes: u64,
    /// The file's mtime as of the scan's `stat` — **used ONLY to rank candidate
    /// rules files, and NEVER to detect change.**
    ///
    /// That distinction is the whole reason this comment exists. [`Fingerprint`]
    /// deliberately stopped recording an mtime (see `edit.rs` DL-3): every
    /// mtime-preserving copy tool breaks the inference from "timestamp unchanged"
    /// to "bytes unchanged", so a timestamp was removed rather than left lying
    /// around as a tempting shortcut. Nothing here reverses that. Change
    /// detection is [`DiscoveredRules::revision`], over the raw bytes, and it
    /// stays that way.
    ///
    /// Ranking is a different question with a different failure mode. A user has
    /// rules files going back years, several of which score identically against a
    /// dropped statement, and the one they touched most recently is the one they
    /// are still importing into — which naturally prefers the current year's
    /// without any filename ever being parsed for a year. Being wrong here costs
    /// a candidate list in a slightly worse order. Being wrong about change
    /// detection costs the user's edits. See
    /// [`crate::rules::matching::rank`], which is the only consumer.
    ///
    /// `None` on a platform or filesystem that does not report one.
    pub modified: Option<std::time::SystemTime>,
    /// [`Fingerprint::token`] over the file's **raw bytes** — the value a later
    /// write path uses as an `If-Match`, so a save cannot land on top of an edit
    /// made elsewhere. [`UNREAD_REVISION`] when the bytes were never read.
    pub revision: String,
    /// Whether the file was read, decoded as UTF-8 and parsed. `false` means the
    /// summary fields below are all empty and nothing here describes the
    /// contents — the entry exists so the file is visible, not so it is usable.
    pub parsed: bool,
    /// The file's top-level `account1`, from [`RulesDoc::settings`].
    pub account1: Option<String>,
    /// The file's top-level `account2`.
    pub account2: Option<String>,
    /// How many conditional constructs the file has: the editable ones plus the
    /// ones that stayed [`ItemKind::Opaque`] for a reason that names a
    /// conditional. This is the number a user recognizes as "my `if` rules".
    pub if_block_count: usize,
    /// How many of `if_block_count` classified as [`ItemKind::IfBlock`], and so
    /// are the ones a later step will let them edit one matcher at a time.
    pub editable_block_count: usize,
    /// How many items of any kind stayed [`ItemKind::Opaque`]. Opaque is never a
    /// failure (see the [`super`] module docs); this is how much of the file the
    /// editor will show read-only.
    pub opaque_item_count: usize,
    /// What discovery noticed about **this file** — over-size, unreadable, not
    /// UTF-8. Deliberately *not* the file's own parse warnings: those belong to
    /// the document a later per-file route returns, and duplicating them here
    /// would make a list response scale with the contents of every file in the
    /// tree. Names only the relative id.
    pub warnings: Vec<Warning>,
    /// The absolute path, unforgeable and inaccessible outside this module.
    path: RulesPath,
    /// The file's identity (`(st_dev, st_ino)` on disk) as of the scan, or
    /// `None` on a backend that has no such identity. See
    /// [`DiscoveredRules::identity_unchanged`].
    identity: Option<FileIdentity>,
    /// What [`Discovery::preview`] needs the rules file to have *said*. Captured
    /// during the scan's parse rather than re-read on demand, so a preview opens
    /// exactly one file — the data file — and can never disagree with the
    /// summary above about which rules file it is describing.
    hints: DataHints,
}

/// The three directives a preview needs, lifted out of [`RulesDoc::settings`]
/// while the scan already has the document open.
///
/// Deliberately a snapshot rather than a borrow of the doc: keeping 200 parsed
/// rules files alive to answer one preview would trade a few hundred bytes for
/// a few megabytes.
#[derive(Debug, Clone, Default)]
struct DataHints {
    /// `source`, verbatim. Still never resolved, globbed or executed *here* —
    /// [`Discovery::locate`] is the only thing that interprets it, under guard.
    source: Option<SourceSetting>,
    /// `separator`, which beats the data file's extension when both are known.
    separator: Option<Separator>,
    /// `skip`, defaulted to hledger's own default of 0. This is what makes the
    /// record at index `skip - 1` the header.
    skip: u32,
}

/// Why a **new** rules file may not be created at an id.
///
/// One variant per guard in [`Discovery::resolve_new`], and the split matters to
/// a caller: two of them are about places this module declined to look and must
/// be reported indistinguishably, while the third is about the set a client can
/// already enumerate. See that method's docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CreateRefusal {
    /// Not a shape a scan could ever have produced, or one it would skip: a
    /// traversal, a hidden component, a `SKIP_DIRS` directory, a name not
    /// ending `.rules`.
    Malformed,
    /// Resolves outside the journal's own directory.
    OutsideRoot,
    /// The directory it would go in is not there, or is not a directory, or is
    /// a symlink. **No directory is ever created** — a rules file goes beside a
    /// journal that already exists.
    DirectoryMissing,
    /// Something is already at that name. Creating and editing are separate
    /// operations on purpose; this is where that separation is enforced.
    Exists,
}

impl From<parse::NewPathRefusal> for CreateRefusal {
    /// The shared guard chain's refusal, under this module's own name.
    ///
    /// A re-badging and not a translation: the variants are one-for-one, and
    /// the type is separate only so a caller matching on it is told which
    /// feature refused.
    fn from(refusal: parse::NewPathRefusal) -> Self {
        match refusal {
            parse::NewPathRefusal::Malformed => Self::Malformed,
            parse::NewPathRefusal::OutsideRoot => Self::OutsideRoot,
            parse::NewPathRefusal::DirectoryMissing => Self::DirectoryMissing,
            parse::NewPathRefusal::Exists => Self::Exists,
        }
    }
}

/// The result of one scan: what was found, and whether it is all of it.
#[derive(Debug, Clone)]
pub struct Discovery {
    /// The vault the scan walked; every later read and resolution goes through
    /// it.
    vault: Arc<dyn Vault>,
    /// The scan root. **Private and never leaves this module** — see the module
    /// docs on path disclosure, and [`Discovery::root_label`] for the one thing
    /// a GUI is given instead.
    root: VaultPath,
    /// The files found, sorted by [`DiscoveredRules::id`], so two scans of an
    /// unchanged tree produce byte-identical output.
    pub files: Vec<DiscoveredRules>,
    /// A cap was hit ([`MAX_RULES_FILES`], [`MAX_RULES_DEPTH`] or the shared
    /// scan's entry budget) and the list is incomplete. Surfaced so the user is
    /// never silently shown a subset — a rules file that is simply *missing*
    /// from an imports screen is a bug report about the wrong thing.
    pub truncated: bool,
    /// What the walk skipped and why, each naming a **relative** path only, and
    /// bounded by the shared scan's warning budget. Warnings about a file that
    /// was still listed live on that file instead.
    pub warnings: Vec<Warning>,
}

/// The first few rows of the data file a rules file describes, so a mapping
/// screen can label `%3` with what column 3 actually contains.
///
/// Everything here is **display only** and lossy: cells are sanitized and
/// truncated ([`sanitize_display`]), the row count is a sample, and nothing in
/// this type is ever written back anywhere. A `Preview` exists to put words next
/// to a column number, not to model the CSV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// Whether there is anything below to show. `false` always comes with a
    /// `reason`, and means **nothing was read** — see [`PreviewUnavailable`].
    pub available: bool,
    /// Why the preview is unavailable, phrased as a variant rather than a string
    /// so the GUI writes the sentence and this module discloses no path.
    pub reason: Option<PreviewUnavailable>,
    /// The data file's NAME only — never a path. Display only, and `None` when
    /// no single concrete file was ever named (a refused `source`, or a glob
    /// that matched nothing).
    pub data_label: Option<String>,
    /// The delimiter the records below were split on: the rules file's
    /// `separator` if it has one, else inferred from the data file's extension.
    /// Reported because a mapping screen that shows the wrong columns is much
    /// easier to debug when it also says which character it split on.
    pub separator: char,
    /// The record at index `skip - 1`, when the rules file has `skip >= 1`.
    /// `None` otherwise — a file with no `skip` has no header row by definition,
    /// and inventing one would label every column with a data value.
    pub header: Option<Vec<String>>,
    /// Up to [`MAX_PREVIEW_ROWS`] records from immediately after `skip`.
    pub rows: Vec<Vec<String>>,
    /// The widest record seen, so the GUI can lay out a column per index even
    /// when the header is short. Never more than [`MAX_PREVIEW_COLUMNS`], since
    /// that is the width at which cells stop being kept at all.
    pub columns: usize,
    /// The read stopped at [`MAX_PREVIEW_BYTES`], so this is a preview of the
    /// data file's first bytes and not of the data file.
    ///
    /// Deliberately **not** set merely because `rows` is a sample: it always is,
    /// so a flag that was always true would tell a GUI nothing.
    pub truncated: bool,
}

/// Why a [`Preview`] has nothing to show. Each variant is a decision to refuse,
/// and on every one of them **nothing on disk was read**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreviewUnavailable {
    /// No data file was found: the rules file has no `source`, and the sibling
    /// its own name implies (`checking.csv.rules` -> `checking.csv`) is not
    /// there — or a `source` glob matched nothing.
    NoDataFile,
    /// The `source` directive contains a `|`, which makes it a **shell command
    /// hledger executes on import**. We never run it. Not with `Command`, not
    /// with a shell, not ever.
    ///
    /// That is the whole variant. There is no mode, flag or future step that
    /// turns it into an execution: a rules file is a document a user downloaded
    /// or was sent, so honouring the pipe would make "look at my import rules" a
    /// remote-code-execution primitive. `super::writable` closes the same hole on
    /// the write side, by refusing to let anyone *author* one through Ledgeline.
    SourceIsCommand,
    /// The `source` names a file outside the journal's own directory — by
    /// traversing out of it, by naming an absolute path elsewhere, by globbing
    /// somewhere above the final component, or by being a **bare filename**,
    /// which hledger resolves against `~/Downloads`. The whole imports feature is
    /// confined to the journal directory, and a data file is not an exception.
    ///
    /// Deliberately returned whether or not the named file exists, so the
    /// distinction between the two never reaches a dialog: a message that
    /// changes when a path outside the root happens to be there is a filesystem
    /// existence oracle.
    SourceOutsideRoot,
    /// The target is a symbolic link, a FIFO, a device, a socket or a directory.
    ///
    /// A symlink is refused rather than resolved, exactly as the scan refuses
    /// one. The FIFO is the case that actually bites: a `read` on one with no
    /// writer blocks forever, so it would not fail the request that asked for a
    /// preview — it would hang it.
    NotRegularFile,
    /// The target exists and is a regular file, but could not be opened or read.
    Unreadable,
    /// The target's bytes are not valid UTF-8. Ledgeline reads UTF-8 CSVs only;
    /// a rules file's `encoding` directive is not honoured here, and guessing at
    /// a code page would put mojibake next to a column number.
    NotUtf8,
    /// The target has no records at all, or none that survive the rules file's
    /// `skip`.
    Empty,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Find every `*.rules` file in the open journal's own directory tree.
///
/// `main_journal_file` is the journal's main source file — `Journal::source_files[0]`
/// (`model.rs`), which is canonicalized and always first. Its *directory* is the
/// scan root — the desktop vault from [`crate::vault::LocalVault::for_journal`] —
/// so the rules surface and the `include` guard confine to exactly the same place.
/// [`discover_in`] is the same scan over any vault.
///
/// Infallible: an unreadable directory, a symlink, a too-large file and a
/// non-UTF-8 file each become a warning naming a RELATIVE path — never an error,
/// and never an absolute path.
///
/// A `main_journal_file` whose bytes are not valid UTF-8 is lossily converted for
/// the root computation, which then names a path that does not exist; the scan
/// fails closed on it (one warning, no files) rather than guessing at a
/// neighbouring directory.
#[must_use]
pub fn discover(main_journal_file: &Path) -> Discovery {
    match LocalVault::for_journal(main_journal_file) {
        Ok((vault, main)) => discover_in(Arc::new(vault), &main),
        // A main file with no usable name: there is no directory to scan, so
        // the scan fails closed on an empty vault (one warning, no files).
        Err(_) => discover_in(
            Arc::new(crate::vault::MemVault::with_root("")),
            &VaultPath::new("missing/journal").unwrap_or_default(),
        ),
    }
}

/// What a rules scan admits: one spec, so [`discover_in`] and
/// [`rules_ids_in`] always agree about which files exist.
const RULES_SCAN: ScanSpec<'static> = ScanSpec {
    name_ok: is_rules_name,
    skip_dirs: SKIP_DIRS,
    max_depth: MAX_RULES_DEPTH,
    max_files: MAX_RULES_FILES,
    follow_links_out: true,
    symlink_note: "import rules are read from real files, or through a link that leads \
                   out of the journal's folder on the desktop",
};

/// The ids [`discover_in`] would list for the same tree, sorted the same way,
/// from the directory listing alone: no rules file is opened.
///
/// For a caller that only needs to notice a rules file appearing or vanishing
/// (the import screen's candidate cards), often, without reading and parsing
/// every file in the tree each time.
#[must_use]
pub fn rules_ids_in(vault: &Arc<dyn Vault>, main: &VaultPath) -> Vec<String> {
    let root = main.parent().unwrap_or_default();
    let mut ids = dirscan::scan(&**vault, root, &RULES_SCAN, |id, _name, _entry| id).files;
    ids.sort();
    ids
}

/// [`discover`] through a vault: every `*.rules` file below `main`'s own
/// directory in `vault`.
#[must_use]
pub fn discover_in(vault: Arc<dyn Vault>, main: &VaultPath) -> Discovery {
    let root = main.parent().unwrap_or_default();
    // The entry's own name is not wanted here — a rules summary is derived from
    // the id — so the shared walk's second argument is dropped.
    let scanned = dirscan::scan(&*vault, root, &RULES_SCAN, |id, _name, entry| {
        describe(&vault, id, entry)
    });
    let mut files = scanned.files;
    // Sorted by id, so two scans of an unchanged tree produce byte-identical
    // output.
    files.sort_by(|a, b| a.id.cmp(&b.id));
    Discovery {
        vault,
        root: scanned.root,
        files,
        truncated: scanned.truncated,
        // Scan-level strings become `Warning`s here: `line: 0` and no item,
        // because there is no item and no line, and 0 is not a line number a
        // parser can produce (they are 1-based).
        warnings: scanned.warnings.into_iter().map(scan_warning).collect(),
    }
}

impl Discovery {
    /// The **one** id -> path resolution in the codebase.
    ///
    /// Exact string equality against this scan's set. Deliberately not
    /// `root.join(id)`: joining would take a client-supplied string and turn it
    /// into a path, which is the operation every traversal bug is made of. Here
    /// the client's string is only ever *compared*, so the path it selects is
    /// one this module built from a `read_dir` name moments earlier.
    ///
    /// Callers should scan, resolve and write within one request. A stale id
    /// simply misses.
    #[must_use]
    pub fn resolve(&self, id: &str) -> Option<&DiscoveredRules> {
        self.files.iter().find(|file| file.id == id)
    }

    /// The scan root's final path component, for a GUI heading ("Rules in
    /// **ledger**"). **Not** the path: everything above the last component is
    /// exactly what must not be disclosed. A root with no final component (`/`,
    /// or a relative `.`) gets a neutral word instead.
    #[must_use]
    pub fn root_label(&self) -> String {
        self.root
            .file_name()
            .or_else(|| {
                self.vault
                    .root()
                    .file_name()
                    .and_then(std::ffi::OsStr::to_str)
            })
            .map_or_else(|| "journal".to_string(), str::to_string)
    }

    /// Where a **new** rules file called `id` would go.
    ///
    /// # Why this exists at all, given [`resolve`](Self::resolve)
    ///
    /// [`resolve`](Self::resolve) can only ever return a file the scan already
    /// found, which is the whole of its security value and is exactly why it
    /// cannot serve a *create*: the file is not there yet, so there is nothing
    /// to match against. `root.join(id)` is unavoidable, so it happens in
    /// [`crate::parse::resolve_new_in`] — once, for both features, beside the
    /// [`crate::parse::confine`] it leans on — under the five guards that
    /// function's docs argue one at a time. This method supplies the three
    /// things that are a rules scan's own (how deep, which directories it would
    /// skip, which names it would list) and wraps the answer in a [`RulesPath`],
    /// so the write path downstream is unchanged and still cannot be handed a
    /// path from anywhere else.
    ///
    /// Sharing it is not tidiness. When there were two copies, the symlinked-
    /// parent test that guard 4 turns on was present in one of them and absent
    /// from the other for as long as both existed.
    ///
    /// # What each refusal may be told to a caller
    ///
    /// [`OutsideRoot`](CreateRefusal::OutsideRoot) and
    /// [`DirectoryMissing`](CreateRefusal::DirectoryMissing) are the two that
    /// could answer a question about the filesystem, so a caller must collapse
    /// them into the same sentence every other resolution failure returns.
    /// [`Exists`](CreateRefusal::Exists) is safe to report as itself: it is only
    /// reachable for a confined, non-hidden `*.rules` name below the root — the
    /// exact set `GET /api/rules` already publishes.
    ///
    /// # Errors
    /// [`CreateRefusal`], one variant per guard.
    pub fn resolve_new(&self, id: &str) -> Result<RulesPath, CreateRefusal> {
        parse::resolve_new_in(
            &*self.vault,
            &self.root,
            id,
            MAX_RULES_DEPTH,
            SKIP_DIRS,
            is_rules_name,
        )
        .map(|path| RulesPath::new(&self.vault, path))
        .map_err(CreateRefusal::from)
    }

    /// Peek at the data file `id`'s rules describe, for column labels in the
    /// mapping UI. Read-only, size-capped, and confined to the scan root.
    ///
    /// `None` **only** when `id` does not resolve — see [`Discovery::resolve`],
    /// which is the same exact-string-equality lookup and the same reason a
    /// client-supplied string never becomes a path. Every other outcome is a
    /// [`Preview`]: a refusal is a [`PreviewUnavailable`] the GUI can explain,
    /// not an error and not an empty result that looks like a working one.
    ///
    /// The data file is found in one of two ways, in this order:
    ///
    /// 1. the rules file's **`source` directive**, resolved relative to the rules
    ///    file's own directory (which is what hledger does), and
    /// 2. otherwise the **sibling** its name implies: `checking.csv.rules` ->
    ///    `checking.csv`, beside it.
    ///
    /// A `source` containing a `|` is a shell command hledger runs on import.
    /// **We never run it. Not with `Command`, not with a shell, not ever** — see
    /// [`PreviewUnavailable::SourceIsCommand`].
    #[must_use]
    pub fn preview(&self, id: &str) -> Option<Preview> {
        let file = self.resolve(id)?;
        let hints = &file.hints;
        Some(match self.locate(file) {
            // No path was resolved, so there is no extension to infer from and
            // nothing whose name may be disclosed.
            Err(refusal) => Preview::unavailable(
                refusal.reason,
                refusal.label,
                delimiter_for(hints.separator.as_ref(), None),
            ),
            Ok(path) => read_preview(&*self.vault, &path, hints),
        })
    }

    /// The data file the rules file `id` reads — its `source` (the newest match
    /// of a glob), else the sibling its name implies — through exactly the
    /// guards [`Discovery::preview`] applies. `None` when `id` does not resolve
    /// or no such file passes them. The live check runs a candidate
    /// rule against it.
    #[must_use]
    pub fn data_file(&self, id: &str) -> Option<VaultPath> {
        self.locate(self.resolve(id)?).ok()
    }

    /// The newest date the `.latest.NAME` dedup marker for `id`'s data file
    /// records, `YYYY-MM-DD` (the marker bounds which
    /// transactions the rules file can have produced).
    ///
    /// hledger keeps the marker beside the data file, keyed to its name. When
    /// the data file is gone (statements are often moved away after an
    /// import), a rules file with no `source` still names it — its sibling —
    /// and the marker is looked for there. Read under the vault's pinned,
    /// capped read, like the rules files themselves; anything that is not a
    /// plain, small file of dates reads as no marker.
    #[must_use]
    pub fn latest_date(&self, id: &str) -> Option<String> {
        /// A marker repeats its newest date once per record that shares it; a
        /// statement has thousands of rows at most.
        const MAX_MARKER_BYTES: u64 = 256 * 1024;
        let file = self.resolve(id)?;
        let data = match self.locate(file) {
            Ok(path) => path,
            Err(_) if file.hints.source.is_none() => file
                .path
                .path
                .parent()?
                .child(&sibling_data_name(id)?)
                .ok()?,
            Err(_) => return None,
        };
        let marker = data
            .parent()?
            .child(&format!(".latest.{}", data.file_name()?))
            .ok()?;
        let (bytes, _) = self
            .vault
            .read_pinned(&marker, Some(MAX_MARKER_BYTES))
            .ok()?;
        String::from_utf8(bytes)
            .ok()?
            .lines()
            .map(str::trim)
            .filter(|line| is_iso_date(line))
            .max()
            .map(str::to_string)
    }

    /// Resolve the data file `file` describes, applying every guard, and return
    /// the **canonical** path to read.
    ///
    /// The order of the two checks below is load-bearing and is not the order
    /// they read in. [`parse::confine`] runs *first*, before any `stat`, because
    /// its answer is the same whether or not a path outside the root exists —
    /// while "not found" versus "not a regular file" is a perfectly good oracle
    /// for whether `/etc/anything` is there. The symlink test then runs on the
    /// path **as constructed**, never on `confine`'s output: `confine`
    /// canonicalizes, and a canonical path has no symlinks left in it to refuse.
    fn locate(&self, file: &DiscoveredRules) -> Result<VaultPath, Refusal> {
        let Some(dir) = file.path.path.parent() else {
            // A rules file with no parent directory cannot be produced by a scan
            // (every id has at least one component below the root), so this is
            // unreachable rather than a case with a better answer.
            return Err(Refusal::bare(PreviewUnavailable::NoDataFile));
        };
        match &file.hints.source {
            Some(source) => self.locate_source(&dir, source),
            None => {
                let Some(name) = sibling_data_name(&file.id) else {
                    return Err(Refusal::bare(PreviewUnavailable::NoDataFile));
                };
                let Ok(sibling) = dir.child(&name) else {
                    return Err(Refusal::named(PreviewUnavailable::NoDataFile, name));
                };
                self.admit(&sibling)
                    .map_err(|reason| Refusal::named(reason, name))
            }
        }
    }

    /// Interpret a `source` directive far enough to name one file, refusing
    /// every shape that would reach outside the journal's own directory.
    fn locate_source(&self, dir: &VaultPath, source: &SourceSetting) -> Result<VaultPath, Refusal> {
        if source.has_command {
            return Err(Refusal::bare(PreviewUnavailable::SourceIsCommand));
        }
        // Trailing whitespace is never part of an intended filename, and a
        // directive's value runs verbatim to end of line (see the `super` module
        // docs on why that asymmetry is hledger's). Trimming here can only make
        // a preview appear where one would otherwise say "no data file"; it
        // cannot widen what is reachable, because every guard below still runs.
        let raw = source.raw.trim();
        if raw.is_empty() {
            return Err(Refusal::bare(PreviewUnavailable::NoDataFile));
        }
        // A `source` with no path separator at all is a BARE FILENAME, which
        // hledger resolves against `~/Downloads` — outside the journal directory
        // this feature is confined to, so it is refused rather than quietly
        // re-pointed at a sibling the user did not name.
        if !raw.contains(std::path::is_separator) {
            return Err(Refusal::bare(PreviewUnavailable::SourceOutsideRoot));
        }

        let value = Path::new(raw);
        let (Some(name), Some(parent)) = (
            value.file_name().and_then(std::ffi::OsStr::to_str),
            value.parent().and_then(Path::to_str),
        ) else {
            // A value that ends in `/` or `..`, or whose final component is not
            // UTF-8: it names a directory or nothing, never a data file.
            return Err(Refusal::bare(PreviewUnavailable::SourceOutsideRoot));
        };

        // A glob in anything but the final component would mean *walking* to
        // find the directory to look in, and a walk driven by a pattern out of a
        // file's contents is the thing this module exists not to do. Refused
        // outright — hledger allows it; we deliberately do not.
        if parent.contains(GLOB_CHARS) {
            return Err(Refusal::bare(PreviewUnavailable::SourceOutsideRoot));
        }

        // Placed in the vault relative to the rules file's own directory, the
        // way `include` is: an absolute value, or one that climbs out, lands
        // nowhere and is refused by containment, not by shape.
        let outside = || Refusal::bare(PreviewUnavailable::SourceOutsideRoot);
        if name.contains(GLOB_CHARS) {
            let directory =
                parse::place_written(&*self.vault, dir, parent, raw).map_err(|_| outside())?;
            self.newest_glob_match(&directory, name)
        } else {
            let target =
                parse::place_written(&*self.vault, dir, raw, raw).map_err(|_| outside())?;
            self.admit(&target)
                .map_err(|reason| Refusal::named(reason, name.to_string()))
        }
    }

    /// hledger reads the **newest** match of a `source` glob, so this does too.
    ///
    /// Matched with one listing of one directory — no descent, and no glob
    /// library — because the only patterns supported are `*` and `?` in the
    /// final component (see [`glob_matches`]). A candidate that fails a guard is
    /// skipped rather than refused, so the answer is the newest *eligible* file;
    /// the winner then goes through exactly the same [`Discovery::admit`] as a
    /// non-glob target.
    fn newest_glob_match(&self, dir: &VaultPath, pattern: &str) -> Result<VaultPath, Refusal> {
        // Confine the DIRECTORY before listing it: a listing of somewhere
        // outside the root is already a disclosure, whatever is done with it.
        let Some(dir) = parse::confine(&*self.vault, &self.root, dir) else {
            return Err(Refusal::bare(PreviewUnavailable::SourceOutsideRoot));
        };
        let Ok(entries) = self.vault.list_dir(&dir, Some(MAX_GLOB_CANDIDATES)) else {
            return Err(Refusal::bare(PreviewUnavailable::NoDataFile));
        };
        let pattern: Vec<char> = pattern.chars().collect();

        let best = entries
            .iter()
            .filter_map(|entry| {
                let name = entry.name();
                // A leading `.` is not matched by `*`, which is both hledger's
                // glob default and this module's own policy on dot entries. It
                // keeps a `.DS_Store` — very often the newest thing in a
                // download directory — from winning on mtime.
                if name.starts_with('.') || !glob_matches(&pattern, name) {
                    return None;
                }
                if entry.kind != EntryKind::File {
                    return None;
                }
                Some((entry.modified_time()?, name.to_string()))
            })
            // Newest wins; the name breaks a tie, so two files written in the
            // same clock tick still resolve the same way on every run.
            .max();

        let Some((_, name)) = best else {
            return Err(Refusal::bare(PreviewUnavailable::NoDataFile));
        };
        let Ok(winner) = dir.child(&name) else {
            return Err(Refusal::bare(PreviewUnavailable::NoDataFile));
        };
        self.admit(&winner)
            .map_err(|reason| Refusal::named(reason, name))
    }

    /// The guards every candidate data file passes, in the order argued for in
    /// [`Discovery::locate`].
    fn admit(&self, path: &VaultPath) -> Result<VaultPath, PreviewUnavailable> {
        let Some(canonical) = parse::confine(&*self.vault, &self.root, path) else {
            return Err(PreviewUnavailable::SourceOutsideRoot);
        };
        // A `stat` that never follows a link, and on the pre-canonical path: the
        // point is to see the link rather than what it points at.
        match self.vault.stat(path) {
            Ok(Some(entry)) if entry.kind == EntryKind::File => Ok(canonical),
            Ok(Some(_)) => Err(PreviewUnavailable::NotRegularFile),
            Ok(None) => Err(PreviewUnavailable::NoDataFile),
            Err(_) => Err(PreviewUnavailable::Unreadable),
        }
    }
}

/// A refusal plus the name it is about, when there is one to name.
///
/// The name is worth carrying because "checking.csv is not there" is a far more
/// actionable dialog than "no data file" — and a file *name* discloses nothing,
/// unlike the directory it sits in. Refusals that never got as far as one
/// concrete name carry `None`.
struct Refusal {
    reason: PreviewUnavailable,
    label: Option<String>,
}

impl Refusal {
    /// A refusal with no file name to show.
    fn bare(reason: PreviewUnavailable) -> Self {
        Self {
            reason,
            label: None,
        }
    }

    /// A refusal about one named file.
    ///
    /// [`PreviewUnavailable::SourceOutsideRoot`] is the exception, and it is
    /// enforced here rather than left to each call site: that refusal is about a
    /// place this module declined to look, so naming what it would have looked
    /// for makes the refusal describe a target OUTSIDE the root. Every other
    /// reason is about a file inside the journal's own directory, where a name is
    /// the useful half of the answer and discloses nothing.
    fn named(reason: PreviewUnavailable, label: String) -> Self {
        match reason {
            PreviewUnavailable::SourceOutsideRoot => Self::bare(reason),
            _ => Self {
                reason,
                label: Some(label),
            },
        }
    }
}

impl DiscoveredRules {
    /// The absolute path, for the one caller that has to open the file.
    #[must_use]
    pub fn path(&self) -> &RulesPath {
        &self.path
    }

    /// Re-`symlink_metadata` the target and require it is still a regular file
    /// with the same `(dev, ino)` recorded at scan time. **Called immediately
    /// before a write.**
    ///
    /// The scan proved the path was a regular file inside the root; that proof
    /// expires the moment the scan ends. Between the scan and the save, the name
    /// can be replaced with a symlink, a FIFO or a different file entirely, and
    /// a write that only re-checked *containment* would happily follow it. Inode
    /// identity is the check that says "the same file", not "a file with the
    /// same name".
    ///
    /// It does not say it *perfectly*: ext4 and tmpfs hand a just-freed inode
    /// number straight back to the next create, so a file removed and recreated
    /// under this name can present the very same `(dev, ino)`. That gap is why
    /// this is one half of a pair — the caller re-reads and re-fingerprints the
    /// bytes immediately before writing, and a recreated file either has
    /// different content, which that check refuses, or identical content, which
    /// is nothing to refuse.
    ///
    /// On a platform with no `(dev, ino)` — where `identity` is `None` — this
    /// degrades to the regular-file check alone, which is weaker, and honestly
    /// so: it can still refuse a name that became a link or a device, but not a
    /// name that became a different regular file.
    #[must_use]
    pub fn identity_unchanged(&self) -> bool {
        dirscan::still_the_same_file(&*self.path.vault, &self.path.path, self.identity)
    }

    /// The `(dev, ino)` the scan admitted, for a [`crate::pinned::Pin`]: the
    /// write then checks it through the descriptor it replaces, right up to the
    /// rename, rather than in a separate `stat` before it.
    #[must_use]
    pub fn identity(&self) -> Option<FileIdentity> {
        self.identity
    }
}

// ---------------------------------------------------------------------------
// One file
// ---------------------------------------------------------------------------

/// Read, fingerprint, parse and summarize one admitted file.
///
/// `entry` is the scan's listing of it, so `size_bytes` and the recorded
/// identity describe the same listing that admitted the file.
fn describe(vault: &Arc<dyn Vault>, id: String, entry: &Entry) -> DiscoveredRules {
    let mut warnings = Vec::new();
    let mut file = DiscoveredRules {
        label: label_for(&id),
        size_bytes: entry.size,
        // Ranking only. See the field.
        modified: entry.modified_time(),
        revision: UNREAD_REVISION.to_string(),
        parsed: false,
        account1: None,
        account2: None,
        if_block_count: 0,
        editable_block_count: 0,
        opaque_item_count: 0,
        warnings: Vec::new(),
        path: RulesPath::new(vault, entry.path.clone()),
        identity: entry.identity,
        hints: DataHints::default(),
        id,
    };

    match read_capped(&**vault, &entry.path) {
        Err(ReadStop::TooLarge) => warnings.push(file_warning(format!(
            "{} is larger than {} KiB, so it is listed but not read",
            file.id,
            MAX_RULES_BYTES / 1024
        ))),
        Err(ReadStop::Unreadable) => warnings.push(file_warning(format!(
            "{} could not be read, so it is listed but its contents are unavailable",
            file.id
        ))),
        Ok(bytes) => {
            // The fingerprint is over the RAW bytes, so it covers a file this
            // module could not decode just as well as one it could.
            file.revision = Fingerprint::of_bytes(&bytes).token();
            match String::from_utf8(bytes) {
                Ok(text) => {
                    let doc = RulesDoc::parse(&text);
                    summarize(&mut file, &doc);
                    if file.hints.source.is_none() && crate::import::review::has_include(&doc) {
                        file.hints.source = included_source(&**vault, &entry.path);
                    }
                    file.parsed = true;
                }
                Err(_) => warnings.push(file_warning(format!(
                    "{} is not valid UTF-8, so it is listed but not parsed; Ledgeline reads and \
                     writes UTF-8 rules files only",
                    file.id
                ))),
            }
        }
    }

    file.warnings = warnings;
    file
}

/// Why a file's bytes were not obtained.
enum ReadStop {
    /// Past [`MAX_RULES_BYTES`], or it grew past it mid-read.
    TooLarge,
    /// Open or read failed, or the name stopped being a regular file between the
    /// scan's listing and the open.
    Unreadable,
}

/// A rules file's text, read under the same cap the scan applies, or `None`
/// when it is past [`MAX_RULES_BYTES`], unreadable, or not UTF-8.
///
/// For a caller that re-reads a file the scan already listed: the scan's own
/// cap is a statement about the file *then*, and a file can grow — or be
/// swapped for an enormous one — between the scan and a second read.
#[must_use]
pub fn read_text(vault: &dyn Vault, path: &VaultPath) -> Option<String> {
    read_capped(vault, path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

/// Read a file, refusing anything past [`MAX_RULES_BYTES`].
///
/// The vault's capped read opens the final component without following a link,
/// insists on a regular file through the open handle, and never reads more than
/// one byte past the cap — so the decision to read cannot be made about one
/// file and carried out on another, and a file that grows mid-read is refused
/// rather than read in full.
fn read_capped(vault: &dyn Vault, path: &VaultPath) -> Result<Vec<u8>, ReadStop> {
    match vault.read_pinned(path, Some(MAX_RULES_BYTES)) {
        Ok((bytes, _)) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => Err(ReadStop::TooLarge),
        Err(_) => Err(ReadStop::Unreadable),
    }
}

/// The `source` a rules file's includes give it, read as the rules engine
/// reads them ([`crate::rules::exec::source_pattern`]): hledger allows one
/// `source` across a file and everything it includes. `None` when there is
/// none or the includes can't be read. A `source | COMMAND` comes back with
/// [`SourceSetting::has_command`] set, so it is refused like one in the file
/// itself.
fn included_source(vault: &dyn Vault, path: &VaultPath) -> Option<SourceSetting> {
    use crate::rules::exec;
    let mut read = |path: &Path| {
        let inside = path
            .to_str()
            .and_then(|path| VaultPath::new(path).ok())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
        read_text(vault, &inside).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
    };
    let program = exec::program::load(Path::new(path.as_str()), &mut read).ok()?;
    match exec::source_pattern(&program) {
        Ok(source) => source.map(|raw| SourceSetting {
            raw,
            has_command: false,
        }),
        Err(_) => program.settings.source.map(|(raw, _)| SourceSetting {
            raw,
            has_command: true,
        }),
    }
}

/// Fill in the summary a list view renders without opening the file.
fn summarize(file: &mut DiscoveredRules, doc: &RulesDoc) {
    let settings = doc.settings();
    file.hints = DataHints {
        source: settings.source.map(|setting| setting.value),
        separator: settings.separator.map(|setting| setting.value),
        // hledger's default is 0. `Settings::skip` is `None` for "the file does
        // not say", which is not the same thing, so the default is chosen here
        // rather than pretended to have been read.
        skip: settings.skip.map_or(0, |setting| setting.value),
    };
    file.account1 = settings.account1.map(|setting| setting.value);
    file.account2 = settings.account2.map(|setting| setting.value);
    file.editable_block_count = doc
        .items()
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::IfBlock(_)))
        .count();
    file.opaque_item_count = doc
        .items()
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::Opaque(_)))
        .count();
    let opaque_conditionals = doc
        .items()
        .iter()
        .filter_map(Item::opaque)
        .filter(|opaque| is_conditional(opaque.reason))
        .count();
    file.if_block_count = file.editable_block_count + opaque_conditionals;
}

/// Whether an [`OpaqueReason`] can only have come from a conditional construct.
///
/// [`OpaqueReason::Unclassified`] is deliberately **not** here even though a
/// degenerate `if` (no matcher, or no assignment) lands there: so does every
/// line that matches no rule shape at all, and inflating a user-facing count by
/// guessing which is which is worse than under-counting a file hledger would
/// reject anyway.
fn is_conditional(reason: OpaqueReason) -> bool {
    match reason {
        OpaqueReason::IfTable
        | OpaqueReason::CombinedMatcher
        | OpaqueReason::MatchGroup
        | OpaqueReason::CommentLikeMatcher
        | OpaqueReason::ControlFlowInBlock
        | OpaqueReason::UnparsedBlockBody => true,
        OpaqueReason::UnparsedDirective | OpaqueReason::EachRow | OpaqueReason::Unclassified => {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// One data file — the CSV column preview
// ---------------------------------------------------------------------------

impl Preview {
    /// A refusal, carrying the reason and nothing that was not already known
    /// before any read was attempted.
    fn unavailable(
        reason: PreviewUnavailable,
        data_label: Option<String>,
        separator: char,
    ) -> Self {
        Self {
            available: false,
            reason: Some(reason),
            data_label,
            separator,
            header: None,
            rows: Vec::new(),
            columns: 0,
            truncated: false,
        }
    }
}

/// Read `path` and shape its first records into a [`Preview`].
///
/// Called only on a path [`Discovery::admit`] already cleared, so this is the
/// bounded read and nothing else: the containment, symlink and file-type
/// arguments are all made before control gets here.
fn read_preview(vault: &dyn Vault, path: &VaultPath, hints: &DataHints) -> Preview {
    let label = path
        .file_name()
        .map(|name| sanitize_display(name, MAX_CELL_CHARS));
    let separator = delimiter_for(hints.separator.as_ref(), Some(Path::new(path.as_str())));

    let (text, truncated) = match read_preview_bytes(vault, path) {
        Ok(read) => read,
        Err(reason) => return Preview::unavailable(reason, label, separator),
    };

    // `flexible` is not a convenience: a bank CSV whose trailer row is short (or
    // whose quoting is a little wrong) must PREVIEW, not fail — the user came
    // here to be shown what is in the file, including the mess.
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter_byte(separator))
        .flexible(true)
        .has_headers(false)
        .from_reader(text.as_bytes());

    let skip = usize::try_from(hints.skip).unwrap_or(usize::MAX);
    let records: Vec<Vec<String>> = reader
        .records()
        // A malformed record ends the preview rather than being skipped past:
        // once the reader has lost the plot, later records are not what the file
        // says, and showing them beside a column number would be a lie.
        .map_while(Result::ok)
        .take(skip.saturating_add(MAX_PREVIEW_ROWS))
        .map(|record| {
            record
                .iter()
                .take(MAX_PREVIEW_COLUMNS)
                .map(|cell| sanitize_display(cell, MAX_CELL_CHARS))
                .collect()
        })
        .collect();

    // hledger skips the first `skip` records, so the LAST of them is the header
    // if there is one at all. `skip 0` means the file has no header row, and
    // labelling the columns with record 0's values would present data as names.
    let header = skip.checked_sub(1).and_then(|at| records.get(at)).cloned();
    let rows: Vec<Vec<String>> = records.into_iter().skip(skip).collect();
    let columns = header
        .iter()
        .chain(rows.iter())
        .map(Vec::len)
        .max()
        .unwrap_or(0);

    if header.is_none() && rows.is_empty() {
        return Preview::unavailable(PreviewUnavailable::Empty, label, separator);
    }
    Preview {
        available: true,
        reason: None,
        data_label: label,
        separator,
        header,
        rows,
        columns,
        truncated,
    }
}

/// Read at most [`MAX_PREVIEW_BYTES`] of `path`, decoded as UTF-8, plus whether
/// the read stopped at the cap.
///
/// Two details are the whole function:
///
/// - The cap is applied by the read itself, so a 40 GB CSV is never in memory —
///   reading and then truncating would be a cap on the *answer*, not on the work.
/// - When the cap is hit, the trailing **partial line is dropped**, at the last
///   `\n` in the bytes. That is what stops a multi-byte character sliced in half
///   at 65,536 bytes from reporting a perfectly good UTF-8 file as
///   [`PreviewUnavailable::NotUtf8`], and it is independently the right thing:
///   the record that line belongs to is truncated, and half a record shown
///   beside a column number is worse than no record.
fn read_preview_bytes(
    vault: &dyn Vault,
    path: &VaultPath,
) -> Result<(String, bool), PreviewUnavailable> {
    // The vault opens the final component without following a link and insists
    // on a regular file through the open handle, so the decision to read cannot
    // be made about one file and carried out on another — and a name that
    // became a FIFO between `admit` and this open is refused, not hung on.
    let mut bytes = vault
        .read_prefix(path, MAX_PREVIEW_BYTES)
        .map_err(|error| match error {
            error if error.is_not_regular_file() => PreviewUnavailable::NotRegularFile,
            VaultError::NotFound { .. } => PreviewUnavailable::NoDataFile,
            _ => PreviewUnavailable::Unreadable,
        })?;

    let truncated = u64::try_from(bytes.len()).unwrap_or(u64::MAX) >= MAX_PREVIEW_BYTES;
    if truncated {
        match bytes.iter().rposition(|byte| *byte == b'\n') {
            Some(at) => bytes.truncate(at + 1),
            // 64 KiB with no line break at all: there is no complete record in
            // it, so there is nothing to keep.
            None => bytes.clear(),
        }
    }
    String::from_utf8(bytes)
        .map(|text| (text, truncated))
        .map_err(|_| PreviewUnavailable::NotUtf8)
}

/// The delimiter a data file's records are split on.
///
/// The rules file's `separator` **beats the extension** — it is what hledger
/// itself obeys, and it is the user saying so explicitly about this very file,
/// where the extension is only a convention about how the file was named.
///
/// A `separator` that is not a single ASCII byte falls back to the extension:
/// hledger's own reader takes one byte too, so honouring a multi-byte character
/// would be splitting records on something hledger cannot split on.
fn delimiter_for(hint: Option<&Separator>, path: Option<&Path>) -> char {
    hint.map(separator_char)
        .filter(char::is_ascii)
        .unwrap_or_else(|| path.map_or(',', delimiter_for_extension))
}

/// What a [`Separator`] means as a character. `tab`/`space` are words in the
/// file and characters everywhere else.
fn separator_char(separator: &Separator) -> char {
    match separator {
        Separator::Char(character) => *character,
        Separator::Tab { .. } => '\t',
        Separator::Space { .. } => ' ',
    }
}

/// The delimiter a data file's **extension** implies, matching hledger's own
/// mapping. Anything else — including no extension at all — is a comma, which is
/// what an unlabelled data file overwhelmingly is.
fn delimiter_for_extension(path: &Path) -> char {
    match path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("ssv") => ';',
        Some("tsv") => '\t',
        _ => ',',
    }
}

/// The delimiter as the single byte `csv::ReaderBuilder` takes.
///
/// [`delimiter_for`] only ever yields an ASCII character, so the fallback is
/// unreachable; it is spelled out rather than asserted because a panic in a
/// preview would take down a request that was only ever asked to look.
fn delimiter_byte(delimiter: char) -> u8 {
    u8::try_from(u32::from(delimiter)).unwrap_or(b',')
}

/// The data file `id`'s own name implies: the file name with the trailing
/// `.rules` removed, so `checking.csv.rules` -> `checking.csv`.
///
/// Only `.rules` comes off, never `.csv.rules` as [`label_for`] strips for
/// display — the `.csv` is the data file's extension, and it is what
/// [`delimiter_for_extension`] reads.
///
/// The slice goes through `str::get` for the same reason [`is_rules_name`] does:
/// the sixth-from-last *byte* of a name need not be a `char` boundary.
fn sibling_data_name(id: &str) -> Option<String> {
    const SUFFIX: &str = ".rules";
    let name = id.rsplit('/').next().unwrap_or(id);
    name.get(..name.len().checked_sub(SUFFIX.len())?)
        .filter(|stem| !stem.is_empty())
        .map(str::to_string)
}

/// Whether `value` is shaped `YYYY-MM-DD` — what a `.latest.NAME` line is.
fn is_iso_date(value: &str) -> bool {
    value.len() == 10
        && value.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

/// The two glob metacharacters supported in a `source`. `[a-z]` classes and `**`
/// are deliberately absent: they are not needed to name a bank's dated export,
/// and every pattern feature is a way for a file's contents to steer a search.
const GLOB_CHARS: [char; 2] = ['*', '?'];

/// Whether `name` matches `pattern`, where `*` matches any run of characters and
/// `?` matches exactly one.
///
/// Iterative with one backtrack point, never recursive — the same reason
/// [`Scan`] uses an explicit stack. The obvious recursive matcher recurses once
/// per `*`, and a pattern is a string out of a *file's contents*, so its depth
/// is chosen by whoever wrote the rules file. A stack overflow is a `SIGABRT`
/// and not a catchable panic.
///
/// Comparison is by `char` and case-sensitive, matching hledger's globbing on
/// the platforms this runs on. A `char` at a time (not a byte) so a `?` matches
/// one character and never half of one.
fn glob_matches(pattern: &[char], name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    let mut at_pattern = 0usize;
    let mut at_name = 0usize;
    // Where to resume if the current `*` turns out to have matched too little.
    let mut star: Option<(usize, usize)> = None;

    while at_name < name.len() {
        match pattern.get(at_pattern) {
            Some('*') => {
                star = Some((at_pattern, at_name));
                at_pattern += 1;
            }
            Some('?') => {
                at_pattern += 1;
                at_name += 1;
            }
            Some(literal) if *literal == name[at_name] => {
                at_pattern += 1;
                at_name += 1;
            }
            // A mismatch is only fatal if there is no `*` to give more to.
            _ => match star {
                Some((star_at, matched_to)) => {
                    at_pattern = star_at + 1;
                    at_name = matched_to + 1;
                    star = Some((star_at, matched_to + 1));
                }
                None => return false,
            },
        }
    }
    // Trailing `*`s may still match nothing; anything else is a shortfall.
    pattern[at_pattern.min(pattern.len())..]
        .iter()
        .all(|remaining| *remaining == '*')
}

// ---------------------------------------------------------------------------
// Names, ids and warnings
// ---------------------------------------------------------------------------

/// Whether `name` names a rules file: it ends in `.rules`, ASCII-case-insensitively,
/// and is more than just `.rules` (which is a dotfile, and would strip to an
/// empty label).
///
/// `str::get` rather than `name[..]`: the last six *bytes* of a name are not
/// necessarily a `char` boundary — `a€bcde` is eight bytes whose sixth-from-last
/// lands mid-`€` — and indexing there is a panic. A filename is attacker-chosen
/// input on this path, so this is a real one, not a theoretical one.
fn is_rules_name(name: &str) -> bool {
    const SUFFIX: &str = ".rules";
    name.len() > SUFFIX.len()
        && name
            .get(name.len() - SUFFIX.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(SUFFIX))
}

/// The display name: the file name with a trailing `.csv.rules` or `.rules`
/// stripped, so `import/2026/bank.csv.rules` shows as `bank`.
///
/// `.csv.rules` is tried first because stripping only `.rules` would leave
/// `bank.csv`, which reads as the data file rather than the rules for it.
///
/// The slice goes through `str::get` for the same reason [`is_rules_name`] does.
///
/// `pub` for the create path, which has to label a file no scan has produced
/// yet. Sharing this rather than re-deriving it there is what stops a drafted
/// document being titled differently from the same file once it is on disk.
#[must_use]
pub fn label_for(id: &str) -> String {
    let name = id.rsplit('/').next().unwrap_or(id);
    let lower = name.to_ascii_lowercase();
    for suffix in [".csv.rules", ".rules"] {
        if lower.ends_with(suffix)
            && let Some(stem) = name.get(..name.len() - suffix.len())
        {
            return stem.to_string();
        }
    }
    name.to_string()
}

/// A warning about the scan rather than about a line of a file.
///
/// [`Warning::item`] is `None` and [`Warning::line`] is 0: there is no item and
/// no line, and 0 is not a line number a parser can produce (they are 1-based).
fn scan_warning(message: String) -> Warning {
    Warning {
        item: None,
        line: 0,
        message,
    }
}

/// A warning about one discovered file as a whole. Same shape as
/// [`scan_warning`]; named separately because the two land in different lists.
fn file_warning(message: String) -> Warning {
    scan_warning(message)
}

// ---------------------------------------------------------------------------
// Unit tests — the pure helpers. The guards are tested end-to-end against a real
// filesystem in `tests/rules_security.rs`, which is where they can actually be
// exercised.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_re_read_gets_the_scans_size_cap() {
        let dir = std::env::temp_dir().join(format!("ledgeline-read-text-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.csv.rules");
        let vault = LocalVault::new(&dir);
        let rules = VaultPath::new("big.csv.rules").unwrap();
        let cap = usize::try_from(MAX_RULES_BYTES).unwrap();
        std::fs::write(&path, "x".repeat(cap)).unwrap();
        assert_eq!(read_text(&vault, &rules).map(|text| text.len()), Some(cap));
        std::fs::write(&path, "x".repeat(cap + 1)).unwrap();
        assert_eq!(read_text(&vault, &rules), None);
        std::fs::write(&path, [0xff]).unwrap();
        assert_eq!(read_text(&vault, &rules), None, "not UTF-8");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_in_play_token_follows_every_included_rules_file() {
        let mem = Arc::new(
            crate::vault::MemVault::new()
                .with_file(
                    "import/bank.csv.rules",
                    "account1 a\ninclude shared.rules\n",
                )
                .with_file("import/shared.rules", "include ../common/deep.rules\n")
                .with_file("common/deep.rules", "if X\n  account2 b\n")
                .with_file("import/unrelated.rules", "account1 z\n"),
        );
        let vault: Arc<dyn Vault> = mem.clone();
        let rules = RulesPath::new(&vault, VaultPath::new("import/bank.csv.rules").unwrap());
        let first = rules.in_play_token();
        assert_eq!(rules.in_play_token(), first, "nothing changed");

        mem.modify_in_place("import/unrelated.rules", "account1 y\n");
        assert_eq!(rules.in_play_token(), first, "a file not in play");

        mem.modify_in_place("common/deep.rules", "if X\n  account2 c\n");
        let deep = rules.in_play_token();
        assert_ne!(deep, first, "an include of an include is in play");

        mem.modify_in_place("import/shared.rules", "include ../common/missing.rules\n");
        let missing = rules.in_play_token();
        assert_ne!(missing, deep, "the include itself changed");
        mem.insert_file("common/missing.rules", "account2 d\n");
        assert_ne!(rules.in_play_token(), missing, "a missing include appeared");

        mem.modify_in_place("import/bank.csv.rules", "account1 b\n");
        assert_ne!(rules.in_play_token(), first, "the chosen file itself");
    }

    #[test]
    fn the_id_listing_names_what_a_full_scan_finds() {
        let mem = Arc::new(
            crate::vault::MemVault::new()
                .with_file("main.journal", "")
                .with_file("import/bank.csv.rules", "account1 a\n")
                .with_file("import/shared.rules", "account2 b\n")
                .with_file("archive/old.csv.rules", "account1 c\n")
                .with_file("import/bank.csv", "date,amount\n"),
        );
        let vault: Arc<dyn Vault> = mem.clone();
        let main = VaultPath::new("main.journal").unwrap();
        let full: Vec<String> = discover_in(Arc::clone(&vault), &main)
            .files
            .into_iter()
            .map(|file| file.id)
            .collect();
        assert_eq!(rules_ids_in(&vault, &main), full);
        assert_eq!(full.len(), 3, "{full:?}");

        mem.insert_file("import/new.csv.rules", "account1 d\n");
        assert!(rules_ids_in(&vault, &main).contains(&"import/new.csv.rules".to_string()));
    }

    #[test]
    fn an_include_cycle_ends() {
        let mem = Arc::new(
            crate::vault::MemVault::new()
                .with_file("a.rules", "include b.rules\n")
                .with_file("b.rules", "include a.rules\n"),
        );
        let vault: Arc<dyn Vault> = mem;
        let rules = RulesPath::new(&vault, VaultPath::new("a.rules").unwrap());
        assert!(!rules.in_play_token().is_empty());
    }

    #[test]
    fn rules_names_are_matched_case_insensitively_and_never_bare() {
        assert!(is_rules_name("checking.csv.rules"));
        assert!(is_rules_name("a.RULES"));
        assert!(is_rules_name("x.Rules"));
        assert!(
            !is_rules_name(".rules"),
            "a bare dotfile is not a rules file"
        );
        assert!(!is_rules_name("rules"));
        assert!(!is_rules_name("checking.rules.bak"));
        assert!(!is_rules_name(""));
    }

    #[test]
    fn a_multibyte_name_shorter_than_the_suffix_check_does_not_panic() {
        // `a€bcde` is eight bytes whose sixth-from-last is inside the `€`.
        // Indexing there would panic, and a filename is attacker-chosen input.
        for name in ["a€bcde", "€", "€€", "€.rules", "a€.rules", "日本語のルール"]
        {
            let _ = is_rules_name(name);
            let _ = label_for(name);
        }
        assert!(is_rules_name("a€.rules"));
        assert_eq!(label_for("a€.rules"), "a€");
        assert!(!is_rules_name("a€bcde"));
    }

    #[test]
    fn labels_strip_the_longest_suffix_first() {
        assert_eq!(label_for("import/2026/bank.csv.rules"), "bank");
        assert_eq!(label_for("checking.rules"), "checking");
        assert_eq!(label_for("a.CSV.RULES"), "a");
        assert_eq!(label_for("odd.name.rules"), "odd.name");
    }

    #[test]
    fn a_scan_warning_points_at_no_line() {
        let warning = scan_warning("x".to_string());
        assert_eq!(warning.item, None);
        assert_eq!(warning.line, 0);
    }

    // -----------------------------------------------------------------------
    // Step 6 — the preview's pure helpers
    // -----------------------------------------------------------------------

    #[test]
    fn the_sibling_data_name_strips_only_the_rules_suffix() {
        // `label_for` strips `.csv.rules` as a unit for DISPLAY; this must not,
        // because the `.csv` is the data file's extension and is what
        // `delimiter_for_extension` reads.
        assert_eq!(
            sibling_data_name("checking.csv.rules").as_deref(),
            Some("checking.csv")
        );
        assert_eq!(
            sibling_data_name("import/2026/bank.csv.rules").as_deref(),
            Some("bank.csv")
        );
        assert_eq!(sibling_data_name("plain.rules").as_deref(), Some("plain"));
        assert_eq!(
            sibling_data_name("a€.rules").as_deref(),
            Some("a€"),
            "a multi-byte name must not be sliced off a char boundary"
        );
        // Names a scan cannot produce, checked anyway: the helper must answer
        // rather than panic, whatever it is handed.
        assert_eq!(sibling_data_name(".rules"), None, "no stem left");
        assert_eq!(sibling_data_name("short"), None);
        assert_eq!(sibling_data_name(""), None);
    }

    #[test]
    fn the_extension_maps_to_hledgers_own_delimiters() {
        let delimiter = |name: &str| delimiter_for_extension(Path::new(name));
        assert_eq!(delimiter("a.csv"), ',');
        assert_eq!(delimiter("a.ssv"), ';');
        assert_eq!(delimiter("a.tsv"), '\t');
        assert_eq!(delimiter("a.TSV"), '\t', "matched case-insensitively");
        assert_eq!(delimiter("a.txt"), ',', "anything else is a comma");
        assert_eq!(delimiter("bank"), ',', "and so is no extension at all");
    }

    #[test]
    fn the_separator_directive_beats_the_extension_unless_it_is_not_one_byte() {
        let tsv = Path::new("a.tsv");
        assert_eq!(delimiter_for(None, Some(tsv)), '\t', "no directive");
        assert_eq!(
            delimiter_for(Some(&Separator::Char(';')), Some(tsv)),
            ';',
            "the directive wins"
        );
        assert_eq!(
            delimiter_for(
                Some(&Separator::Space {
                    raw: "SPACE".into()
                }),
                Some(tsv)
            ),
            ' '
        );
        assert_eq!(
            delimiter_for(Some(&Separator::Char('€')), Some(tsv)),
            '\t',
            "a multi-byte separator is not one hledger's reader can split on \
             either, so the extension is the better answer"
        );
        assert_eq!(delimiter_for(None, None), ',', "nothing known at all");
    }

    #[test]
    fn the_delimiter_byte_never_panics_on_a_non_ascii_char() {
        // Unreachable via `delimiter_for`, which filters to ASCII — asserted so
        // a future caller cannot make a preview panic instead of degrade.
        assert_eq!(delimiter_byte(','), b',');
        assert_eq!(delimiter_byte('\t'), b'\t');
        assert_eq!(delimiter_byte('€'), b',');
    }

    #[test]
    fn globs_match_only_star_and_question_in_one_component() {
        let matches =
            |pattern: &str, name: &str| glob_matches(&pattern.chars().collect::<Vec<_>>(), name);
        assert!(matches("bank*.csv", "bank.csv"), "`*` may match nothing");
        assert!(matches("bank*.csv", "bank-2026-07.csv"));
        assert!(!matches("bank*.csv", "statement.csv"));
        assert!(
            !matches("bank*.csv", "bank.csv.bak"),
            "anchored at both ends"
        );
        assert!(matches("bank-?.csv", "bank-1.csv"));
        assert!(!matches("bank-?.csv", "bank-12.csv"), "`?` is exactly one");
        assert!(matches("*", "anything"));
        assert!(matches("*", ""), "and `*` alone matches the empty name");
        assert!(matches("**", "abc"), "adjacent stars are not special");
        assert!(matches("a*b*c", "abc"));
        assert!(matches("a*b*c", "axxbyyc"));
        assert!(!matches("a*b*c", "axxbyy"));
        // A `?` counts CHARACTERS, not bytes: `é` is two bytes and one `?`.
        assert!(matches("caf?.csv", "café.csv"));
        assert!(!matches("caf??.csv", "café.csv"));
        // A pattern is a string out of a file's contents, so pathological ones
        // must terminate quickly rather than recurse. `a*a*a*…*b` over a run of
        // `a`s with no `b` is the classic case that makes a backtracking matcher
        // exponential; one backtrack point keeps it linear in the two lengths.
        assert!(!matches(&format!("{}b", "*a".repeat(40)), &"a".repeat(60)));
        assert!(matches(&"*a".repeat(40), &"a".repeat(60)));
        assert!(!matches(&"*a".repeat(40), &"a".repeat(30)));
    }
}
