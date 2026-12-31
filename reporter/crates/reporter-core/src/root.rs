//! The folder a user opens: finding its reports, deciding which
//! journals a report reads, and the pre-flight gate that must pass
//! before hledger may read them.
//!
//! Everything goes through a [`Vault`], so this module is iOS-safe; the
//! desktop hands in a [`LocalVault`] that follows links out
//! ([`ReportRoot::local`]).
//!
//! # Files outside the folder: as Ledgeline reads them
//!
//! Reporter reads files outside the opened folder exactly as Ledgeline's
//! desktop does (#157, PR #164; Patrick 2026-12-07): a symlink
//! that leads out, and every `include` form hledger accepts out of the folder
//! (`../x`, an absolute path, `~/x`), are followed — by the same vault
//! ([`LocalVault::following_links_out`]) and the same parser guards, never a
//! copy of them. Those guards refuse a hidden target (a name starting with
//! `.`), a system folder (`/etc`, `/usr`, `/var`, `/System`, `/Library`,
//! `C:\Windows`, … — `~/Library` is allowed, iCloud lives there) at every hop
//! of a link chain, a network or device path (`\\server\…`, `//server/…`,
//! `\\?\…`, `\\.\…`, `/net/…`), and anything but a regular file; the glob
//! budget applies outside the folder too; an include inside a symlinked file
//! that lands outside the folder where the folder has no name for it stays
//! refused; and an outside file's text never reaches an error. A refusal
//! carries its [`IncludeRefusal`], so the message says why.
//!
//! Reading out is not writing out: Reporter never writes outside the folder
//! automatically, nor through a link out of it ([`ReportRoot::may_write`],
//! for the snapshot writer). And it is never silent: [`Inputs`]
//! lists every file read from outside the folder
//! ([`Inputs::outside_files`]), for a visible notice.
//!
//! # Which journals a report reads
//!
//! 1. Frontmatter `journal:` (a string or a list). Each entry is relative to
//!    the report's own folder, or to the root when it starts with `/` (as
//!    `@/x.args` is). It is judged as an `include` written there would be
//!    ([`admit_named_journal`]), so it may leave the root (`../shared/x.journal`,
//!    `~/books/x.journal`, a drive-absolute path on Windows, a link out) under
//!    the guards above; it must have a journal extension
//!    ([`JOURNAL_EXTENSIONS`]) and be a regular file.
//! 2. Otherwise a hand-made `ledgeline.toml` at the root with
//!    `[reporter] journal = "…"` (a string or a list, root-relative, judged
//!    the same way). It is only read, never created or written. An explicit
//!    setting wins over a guess (Patrick, 2026-12-07).
//! 3. Otherwise the root's **only standalone journal**: a journal file under
//!    the root that no other journal under the root includes (the native
//!    parse decides, so it is the include graph hledger would follow).
//! 4. Otherwise an error asking the author to choose ([`InputsError::NoJournal`]).
//!
//! The Track and Metrics area reads the same journals as a report with no
//! `journal:` (or every standalone journal when there are several), unless
//! a hand-made `[reporter] journals` narrows it
//! ([`ReportRoot::track_journals_setting`]): journals inside the folder only.
//!
//! # The pre-flight gate
//!
//! hledger follows every `include`, wherever it points. So before it runs,
//! each journal is parsed natively ([`parse_journal_in`]) through this root's
//! vault, which applies the guards above: anything they or the parser refuse
//! stops the report with [`InputsError::Refused`], and hledger never runs.
//! The engine does it again right before each run ([`Inputs::check_again`]):
//! a pre-flight is kept for as long as nothing is seen to change.
//! hledger is then handed each journal by its absolute path. Every file the
//! parse read comes back with its content fingerprint ([`Inputs::sources`]),
//! which is what the engine's cache keys on.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ledgeline_core::accrual::receivables::Matching;
use ledgeline_core::commands::{Answer, CommandError, Loads, load};
use ledgeline_core::dirscan::list_books_files;
use ledgeline_core::journals::files_outside;
use ledgeline_core::ledger_file::{self, LEDGER_FILE, LedgerFile};

/// The `[reporter]` key that narrows the journals Track reads.
pub const TRACK_JOURNALS: &str = "journals";

/// `[reporter] journals`, read ([`ReportRoot::track_journals_setting`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackJournals {
    /// The journals Track reads, in the order listed, root-relative.
    pub journals: Vec<VaultPath>,
    /// One line per entry left out, for the Problems drawer.
    pub warnings: Vec<String>,
}

use ledgeline_core::model::Journal;
use ledgeline_core::parse::{
    IncludeRefusal, ParseError, ParsedJournal, admit_named_journal, parse_journal_in,
};
use ledgeline_core::report_options::ReportOptions;
use ledgeline_core::vault::{
    LinkedOut, LocalVault, Vault, VaultError, VaultPath, canonicalize_existing_prefix,
    network_or_device,
};
use thiserror::Error;

use crate::blocks::KindId;
use crate::grammar::{ArgsPath, ArgsResolver, BlockBody};
use crate::redact::Redactor;
use crate::report::{Frontmatter, Report, SnapshotImages};
use crate::template::{MAX_TEMPLATE_BYTES, TemplateError, TemplatePath};
use crate::text::has_control;

/// The file extensions hledger reads as journals.
pub const JOURNAL_EXTENSIONS: [&str; 6] =
    ["journal", "j", "hledger", "ledger", "timedot", "timeclock"];

/// The largest report file read.
pub const MAX_REPORT_BYTES: u64 = 4 << 20;

/// The largest args file read.
pub const MAX_ARGS_BYTES: u64 = 64 << 10;

/// How deep, and over how many files, the root is scanned for reports and
/// journals. The scan skips dot-folders, `node_modules`, `target`, `build`
/// and `dist`, and never follows a symlink.
pub(crate) const SCAN_DEPTH: usize = 16;
pub(crate) const SCAN_FILES: usize = 20_000;

/// Whether `name` has a journal extension.
#[must_use]
pub fn is_journal_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| JOURNAL_EXTENSIONS.contains(&ext))
}

fn is_markdown_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// Why a guard refused a journal entry, in a report author's terms.
fn refusal_reason(refusal: IncludeRefusal) -> &'static str {
    match refusal {
        IncludeRefusal::Hidden => {
            "it leads into a hidden location (a file or folder whose name starts with '.'), \
             which reports never read"
        }
        IncludeRefusal::System => {
            "it leads into a system folder (such as /etc, /usr or C:\\Windows), which reports \
             never read"
        }
        IncludeRefusal::Network => {
            "it is a network or device path, which reports never read; copy the file to this \
             computer and name it there"
        }
        IncludeRefusal::NotRegularFile => "it is not a regular file (a pipe, socket or device)",
        IncludeRefusal::BeyondLinkedFolder => {
            "it lies beyond a linked folder, where the report folder has no name for it"
        }
        IncludeRefusal::NotFollowed => {
            "it is outside the report folder, and these books can't be read from outside it"
        }
    }
}

/// Why [`ReportRoot::may_write`] refused a path.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WriteRefused {
    /// The path names a file outside the root.
    #[error("{0} is outside the report folder; Reporter never writes there")]
    Outside(String),
    /// The path, or a folder on its way, is a link that leads out of the root
    /// (or into a place no vault follows one).
    #[error("{0} leads out of the report folder through a link; Reporter never writes through one")]
    LinkedOut(String),
    /// Where the path leads could not be decided.
    #[error("{path}: {message}")]
    Unresolved {
        /// Root-relative.
        path: String,
        /// Why.
        message: String,
    },
}

/// Why a report can't get its inputs.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InputsError {
    /// A `journal:` (or `[reporter] journal`) entry that can't be used.
    #[error("journal `{entry}`: {why}")]
    BadEntry {
        /// The entry as written.
        entry: String,
        /// Why.
        why: String,
        /// The guard that refused it, when one did.
        refusal: Option<IncludeRefusal>,
    },
    /// No journal was named and none could be chosen.
    #[error("{}", no_journal_message(candidates))]
    NoJournal {
        /// The root's standalone journals (none, or more than one).
        candidates: Vec<String>,
    },
    /// `ledgeline.toml` exists but can't be read.
    #[error("ledgeline.toml {0}")]
    Settings(String),
    /// The pre-flight parse refused a journal; hledger did not run.
    #[error("{}", refused_message(journal, message))]
    Refused {
        /// The journal, root-relative (`../x` for one outside the root).
        journal: String,
        /// The parser's reason, with absolute paths redacted.
        message: String,
        /// The guard that refused an include, when one did.
        refusal: Option<IncludeRefusal>,
    },
    /// A file (a report) couldn't be read.
    #[error("{path}: {message}")]
    Unreadable {
        /// Root-relative.
        path: String,
        /// Why.
        message: String,
    },
    /// The vault has no local files to hand hledger (a phone's folder).
    #[error("these books have no local files for hledger to read")]
    NoLocalFiles,
}

impl InputsError {
    /// The error in words that never mention hledger, for a place where it
    /// has no part (a phone, a native widget).
    #[must_use]
    pub fn without_hledger(&self) -> String {
        match self {
            Self::Refused {
                journal, message, ..
            } => refused_plainly(journal, message),
            other => other.to_string(),
        }
    }
}

/// Where hledger can't run at all, not running it is no news.
fn refused_message(journal: &str, message: &str) -> String {
    if cfg!(feature = "hledger") {
        format!("{journal} was refused before hledger ran (hledger did not run): {message}")
    } else {
        refused_plainly(journal, message)
    }
}

fn refused_plainly(journal: &str, message: &str) -> String {
    let message = message.strip_prefix("include error: ").unwrap_or(message);
    // "could not read x: why" already names the journal.
    if message.contains(journal) {
        message.to_string()
    } else {
        format!("{journal}: {message}")
    }
}

fn no_journal_message(candidates: &[String]) -> String {
    match candidates {
        [] => "no journal for this report: none was found under the folder; name one with \
               `journal:` in the frontmatter"
            .to_string(),
        many => format!(
            "no journal for this report: the folder has {} standalone journals ({}); choose one \
             with `journal:` in the frontmatter, or set `[reporter] journal` in ledgeline.toml",
            many.len(),
            many.join(", ")
        ),
    }
}

/// How a report's journals were chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalSource {
    /// Its own `journal:`.
    Frontmatter,
    /// The root's only standalone journal.
    OnlyStandalone,
    /// `ledgeline.toml [reporter] journal`.
    Settings,
}

/// A report's journals, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journals {
    /// The journals, one `-f` each, in order.
    pub paths: Vec<VaultPath>,
    /// How they were chosen.
    pub source: JournalSource,
}

/// One file the pre-flight parse read, and its content fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceStamp {
    /// Where it is.
    pub path: VaultPath,
    /// [`ledgeline_core::vault::Revision::token`] of the bytes parsed.
    pub revision: String,
}

/// What an engine needs to run a report's blocks: journals that passed
/// pre-flight. Only [`ReportRoot::preflight`] makes one.
#[derive(Debug, Clone)]
pub struct Inputs {
    vault: Arc<dyn Vault>,
    root: PathBuf,
    journals: Vec<VaultPath>,
    local_files: Option<Vec<PathBuf>>,
    sources: Vec<SourceStamp>,
    outside: Vec<String>,
    redactor: Redactor,
    parsed: Arc<[ParsedJournal]>,
    aging_match: Result<Matching, String>,
    read: Arc<ReadOnce>,
}

/// What the blocks over one [`Inputs`] read of its journals, worked out once.
#[derive(Debug, Default)]
struct ReadOnce {
    /// For hledger's commands.
    hledger: Loads,
    /// For Reporter's own: `None` where that is the one journal as parsed.
    joined: OnceLock<Option<Journal>>,
}

impl Inputs {
    /// The root's local path (hledger's working directory). For a vault
    /// with no local files, the vault's opaque root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The journals, root-relative.
    #[must_use]
    pub fn journals(&self) -> &[VaultPath] {
        &self.journals
    }

    /// The journals' local paths (hledger's `-f`s), when the vault has them.
    #[must_use]
    pub fn local_files(&self) -> Option<&[PathBuf]> {
        self.local_files.as_deref()
    }

    /// Every file the pre-flight read (journals and their includes, CSV data
    /// and its rules files among them) with its fingerprint: if any changes, a
    /// cached result is stale. Rules looked for and not found are here too,
    /// with an empty one.
    #[must_use]
    pub fn sources(&self) -> &[SourceStamp] {
        &self.sources
    }

    /// The files read from outside the root — journals and their includes,
    /// by a path or through a link out — named as the user would find them
    /// from the root (`../shared/x.journal`, or a link by its own name), in
    /// order, each once: what the notice that says so lists
    /// ([`ledgeline_core::journals::files_outside`]). Empty when everything
    /// was read from inside.
    #[must_use]
    pub fn outside_files(&self) -> &[String] {
        &self.outside
    }

    /// Rewrites the root (to relative paths), the files read from outside it
    /// (to [their spellings](Self::outside_files)) and the home folder (to
    /// `~`) out of messages.
    #[must_use]
    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    /// The pre-flight's own parse of each journal, in order: what
    /// Reporter's report commands compute from.
    #[must_use]
    pub fn parsed(&self) -> &[ParsedJournal] {
        &self.parsed
    }

    /// The answer to an hledger command with `options` over the journals.
    ///
    /// # Errors
    /// As [`ledgeline_core::commands::run`].
    pub(crate) fn run(&self, options: &ReportOptions) -> Result<Answer, CommandError> {
        let files: Vec<&Journal> = self.parsed.iter().map(|p| &p.journal).collect();
        self.read.hledger.run(&files, options)
    }

    /// The journals as the one Reporter's own commands read ([`load::join`]):
    /// each file's transactions, declarations and prices in order, every
    /// file's declarations counting for all of them. An entry balanced by two
    /// commodities has the cost hledger infers for it on every read. `None`
    /// for no journals (pre-flight never makes that).
    pub(crate) fn joined(&self) -> Option<&Journal> {
        let joined = self.read.joined.get_or_init(|| {
            let mut files = self.parsed.iter().map(|p| Cow::Borrowed(&p.journal));
            let first = files.next()?;
            let joined = files.fold(first, |all, next| {
                Cow::Owned(load::join(all.into_owned(), next.into_owned()))
            });
            match ledgeline_core::implied_costs::apply_cow(joined) {
                Cow::Borrowed(_) => None,
                Cow::Owned(journal) => Some(journal),
            }
        });
        joined
            .as_ref()
            .or_else(|| self.parsed.first().map(|p| &p.journal))
    }

    /// Pre-flight the files again as they are now: what a caller does right
    /// before hledger reads them, since they may have changed since these
    /// inputs were made. Whether they are still what was read then.
    ///
    /// # Errors
    /// As [`ReportRoot::preflight`]: hledger must not run.
    pub fn check_again(&self) -> Result<bool, InputsError> {
        let parsed = parse_all(self.vault.as_ref(), &self.journals, &self.redactor)?;
        match unread_data(&self.journals, &parsed, &self.redactor) {
            Some(error) => Err(error),
            None => Ok(stamps(&parsed) == self.sources),
        }
    }

    /// The journals' account hints (`better:`, `target:` tags) for
    /// [`crate::RenderContext::hints`], read from the pre-flight's parse, and
    /// a warning for each tag value that can't be read.
    #[must_use]
    pub fn account_hints(&self) -> (Vec<crate::render::AccountHint>, Vec<crate::Warning>) {
        crate::render::account_hints(self.parsed.iter().flat_map(|p| &p.journal.accounts))
    }

    /// How `aging` and `balances` match payments to invoices: `[reporter]
    /// aging-match` in a hand-made `ledgeline.toml` (`invoice-tag`, `links`
    /// or `fifo`), else the books' pinned `[ui] receivableMatching`, else the
    /// shared preference (`invoice-tag` by default); or why a value can't be
    /// used.
    ///
    /// # Errors
    /// The setting's value, when it is neither.
    pub fn aging_match(&self) -> Result<Matching, &str> {
        self.aging_match.as_ref().copied().map_err(String::as_str)
    }
}

/// `[reporter] aging-match`'s values: the shared `receivableMatching`
/// preference's.
pub const AGING_MATCH_VALUES: [(&str, Matching); 3] = Matching::NAMES;

/// The folder a user opened: its vault, and what's worth computing once.
#[derive(Debug)]
pub struct ReportRoot {
    vault: Arc<dyn Vault>,
    /// [`standalone_journals`](Self::standalone_journals), once worked out;
    /// emptied by [`forget_journals`](Self::forget_journals) when journals
    /// change on disk.
    standalone: Mutex<Option<Arc<[VaultPath]>>>,
    /// The shared `receivableMatching` preference, as the app read it: what
    /// `aging` and `balances` match by when the folder's `ledgeline.toml`
    /// doesn't say.
    receivable_matching: std::sync::RwLock<Matching>,
}

impl ReportRoot {
    /// A root over any vault.
    #[must_use]
    pub fn new(vault: Box<dyn Vault>) -> Self {
        Self::shared(Arc::from(vault))
    }

    /// A root over a vault the caller goes on using.
    #[must_use]
    pub fn shared(vault: Arc<dyn Vault>) -> Self {
        Self {
            vault,
            standalone: Mutex::new(None),
            receivable_matching: std::sync::RwLock::new(Matching::default()),
        }
    }

    /// Match payments as the shared `receivableMatching` preference says
    /// when the folder's `ledgeline.toml` names no matching (pre-flights from
    /// now on).
    pub fn set_receivable_matching(&self, matching: Matching) {
        *self
            .receivable_matching
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = matching;
    }

    /// A root over a local folder, read as Ledgeline's desktop reads one: its
    /// vault follows links and paths out of the folder under Ledgeline's
    /// guards (see the [module docs](self)).
    #[must_use]
    pub fn local(root: &Path) -> Self {
        Self::new(Box::new(LocalVault::new(root).following_links_out()))
    }

    /// A root over a local folder whose vault follows nothing out of it: a
    /// journal, an include or a link that leads outside is refused
    /// ([`IncludeRefusal::NotFollowed`]) before the file is opened, instead
    /// of read and listed in [`Inputs::outside_files`].
    #[must_use]
    pub fn local_inside_only(root: &Path) -> Self {
        Self::new(Box::new(LocalVault::new(root)))
    }

    /// The vault.
    #[must_use]
    pub fn vault(&self) -> &dyn Vault {
        self.vault.as_ref()
    }

    /// Every `*.md` under the root whose frontmatter says `type: report`,
    /// sorted, and whether the scan's budget cut the list short.
    #[must_use]
    pub fn report_paths(&self) -> (Vec<VaultPath>, bool) {
        let (files, truncated) = list_books_files(
            self.vault(),
            VaultPath::root(),
            is_markdown_name,
            SCAN_DEPTH,
            SCAN_FILES,
        );
        let reports = files
            .into_iter()
            .filter_map(|(id, _)| VaultPath::new(&id).ok())
            .filter(|path| {
                self.read_text(path, MAX_REPORT_BYTES)
                    .is_ok_and(|text| Frontmatter::parse(&text, &mut Vec::new()).is_report())
            })
            .collect();
        (reports, truncated)
    }

    /// Read and parse the report at `path`.
    ///
    /// # Errors
    /// [`InputsError::Unreadable`] when it can't be read as UTF-8 text.
    pub fn load(&self, path: &VaultPath) -> Result<Report, InputsError> {
        let text =
            self.read_text(path, MAX_REPORT_BYTES)
                .map_err(|message| InputsError::Unreadable {
                    path: path.to_string(),
                    message,
                })?;
        Ok(Report::parse(&text))
    }

    /// The args resolver for blocks of the report at `report`: `@x.args`
    /// relative to its folder, `@/x.args` from the root.
    #[must_use]
    pub fn args(&self, report: &VaultPath) -> VaultArgs<'_> {
        VaultArgs {
            vault: self.vault(),
            report_dir: report.parent().unwrap_or_default().to_string(),
        }
    }

    /// The journals the report at `report` reads (see the [module
    /// docs](self) for the order of fallbacks).
    ///
    /// # Errors
    /// [`InputsError::BadEntry`] for an entry that can't be used,
    /// [`InputsError::NoJournal`] when none is named and none can be chosen,
    /// [`InputsError::Settings`] when `ledgeline.toml` is needed and broken.
    pub fn resolve_journals(
        &self,
        report: &VaultPath,
        frontmatter: &Frontmatter,
    ) -> Result<Journals, InputsError> {
        let report_dir = report.parent().unwrap_or_default();
        if !frontmatter.journals.is_empty() {
            return Ok(Journals {
                paths: self.resolve_entries(&report_dir, &frontmatter.journals)?,
                source: JournalSource::Frontmatter,
            });
        }
        if let Some(entries) = self.settings_journals()? {
            return Ok(Journals {
                paths: self.resolve_entries(&VaultPath::root(), &entries)?,
                source: JournalSource::Settings,
            });
        }
        if let [only] = &*self.standalone_journals() {
            return Ok(Journals {
                paths: vec![only.clone()],
                source: JournalSource::OnlyStandalone,
            });
        }
        Err(InputsError::NoJournal {
            candidates: self
                .standalone_journals()
                .iter()
                .map(ToString::to_string)
                .collect(),
        })
    }

    /// The folder's main journals, the ones a new report reads
    /// unless the author picks others: `[reporter] journal` from a hand-made
    /// `ledgeline.toml` (each entry that resolves), else the shallowest
    /// standalone journal named `all` or `main` (`all` first), else the only
    /// standalone journal. Empty when there is no such choice.
    pub fn main_journals(&self) -> Vec<VaultPath> {
        if let Ok(Some(entries)) = self.settings_journals() {
            let resolved: Vec<VaultPath> = entries
                .iter()
                .filter_map(|e| self.resolve_entry(&VaultPath::root(), e).ok())
                .collect();
            if !resolved.is_empty() {
                return resolved;
            }
        }
        let standalone = self.standalone_journals();
        let named = |stem: &str| {
            standalone
                .iter()
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.rsplit_once('.'))
                        .is_some_and(|(s, _)| s.eq_ignore_ascii_case(stem))
                })
                .min_by_key(|p| p.as_str().matches('/').count())
                .cloned()
        };
        let chosen = match (named("all"), named("main")) {
            (Some(all), Some(main)) => {
                let depth = |p: &VaultPath| p.as_str().matches('/').count();
                Some(if depth(&main) < depth(&all) {
                    main
                } else {
                    all
                })
            }
            (Some(one), None) | (None, Some(one)) => Some(one),
            (None, None) => match &*standalone {
                [only] => Some(only.clone()),
                _ => None,
            },
        };
        chosen.into_iter().collect()
    }

    /// The journal files under the root that no other journal under the root
    /// includes, sorted. Worked out once, then kept until
    /// [`forget_journals`](Self::forget_journals).
    pub fn standalone_journals(&self) -> Arc<[VaultPath]> {
        // Held while scanning: a second caller waits for this scan rather
        // than running its own, and a forget waits for it to land.
        let mut cached = self
            .standalone
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(cached.get_or_insert_with(|| {
            let (files, _) = list_books_files(
                self.vault(),
                VaultPath::root(),
                is_journal_name,
                SCAN_DEPTH,
                SCAN_FILES,
            );
            let journals: Vec<VaultPath> = files
                .into_iter()
                .filter_map(|(id, _)| VaultPath::new(&id).ok())
                .collect();
            // A file already seen as included needs no parse of its own: its
            // includes were read as part of its includer's.
            let included = journals.iter().fold(HashSet::new(), |mut included, path| {
                if !included.contains(path)
                    && let Ok(parsed) = parse_journal_in(self.vault(), path, &HashMap::new())
                {
                    included.extend(parsed.sources.into_iter().skip(1).map(|s| s.path));
                }
                included
            });
            journals
                .into_iter()
                .filter(|path| !included.contains(path))
                .collect()
        }))
    }

    /// Forget [`standalone_journals`](Self::standalone_journals): a journal
    /// was added, removed, renamed or had its includes edited, so the next
    /// call scans the folder again.
    pub fn forget_journals(&self) {
        *self
            .standalone
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The pre-flight gate: parse each journal natively through the vault;
    /// any refusal stops here, before hledger.
    ///
    /// # Errors
    /// [`InputsError::Refused`] with the parser's (redacted) reason.
    pub fn preflight(&self, journals: &[VaultPath]) -> Result<Inputs, InputsError> {
        let root = self.vault().root().to_path_buf();
        let base = std::env::home_dir()
            .filter(|home| home.is_absolute())
            .map_or_else(Redactor::default, |home| {
                Redactor::default().hide_home(&home)
            })
            .hide_prefix(&root);
        let parsed = parse_all(self.vault(), journals, &base)?;
        let outside = files_outside(
            self.vault(),
            &VaultPath::root(),
            parsed.iter().flat_map(|p| p.journal.dependencies()),
        );
        let sources = stamps(&parsed);
        let redactor = self.outside_names(&sources, &outside, base);
        if let Some(error) = unread_data(journals, &parsed, &redactor) {
            return Err(error);
        }
        let local_files = journals
            .iter()
            .map(|journal| self.vault().local_path(journal))
            .collect();
        Ok(Inputs {
            vault: Arc::clone(&self.vault),
            root,
            journals: journals.to_vec(),
            local_files,
            sources,
            outside,
            redactor,
            parsed: parsed.into(),
            aging_match: self.aging_match_setting(),
            read: Arc::default(),
        })
    }

    /// `[reporter] aging-match` from a hand-made `ledgeline.toml` at the
    /// root (only read, never written), else its `[ui] receivableMatching`
    /// pin, else the shared preference ([`Self::set_receivable_matching`]);
    /// or why a value can't be used (an unreadable file, an unknown value). A
    /// typo must not silently change an aging report's numbers, so it is an
    /// error, not the default.
    fn aging_match_setting(&self) -> Result<Matching, String> {
        let shared = *self
            .receivable_matching
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = VaultPath::root()
            .child(LEDGER_FILE)
            .map_err(|e| e.to_string())?;
        let document = match ledger_file::read(self.vault(), &path) {
            LedgerFile::Missing => return Ok(shared),
            LedgerFile::Unusable(why) => return Err(format!("ledgeline.toml {why}")),
            LedgerFile::Present { document, .. } => document,
        };
        let (item, name) = match document.get("reporter").and_then(|t| t.get("aging-match")) {
            Some(item) => (item, "[reporter] aging-match"),
            None => match document.get("ui").and_then(|t| t.get("receivableMatching")) {
                Some(item) => (item, "[ui] receivableMatching"),
                None => return Ok(shared),
            },
        };
        let names = || {
            AGING_MATCH_VALUES
                .iter()
                .map(|(name, _)| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let value = item.as_str().unwrap_or_default();
        Matching::of_name(value).ok_or_else(|| {
            format!(
                "ledgeline.toml: `{name}` should be one of {}, not `{}`",
                names(),
                value.escape_debug()
            )
        })
    }

    /// `redactor`, also renaming each source read from outside the root —
    /// its local path and, through a link, where that leads — to its
    /// spelling in `outside`.
    fn outside_names(
        &self,
        sources: &[SourceStamp],
        outside: &[String],
        redactor: Redactor,
    ) -> Redactor {
        let root_key = self.vault().key(&VaultPath::root());
        sources
            .iter()
            .filter_map(|source| {
                let local = self.vault().local_path(&source.path)?;
                let shown = VaultPath::reaching(&root_key, &local).ok()?.to_string();
                outside.contains(&shown).then_some((source, local, shown))
            })
            .fold(redactor, |redactor, (source, local, shown)| {
                let redactor = redactor.rename(&local, &shown);
                match self.vault().follow_link_out(&source.path) {
                    Ok(Some(LinkedOut { target, .. })) => redactor.rename(&target, &shown),
                    _ => redactor,
                }
            })
    }

    /// Whether Reporter may write `path` (a snapshot, later an entry): only
    /// inside the root, and never through a link that leads out of it — the
    /// path itself or any folder on its way (files outside the
    /// folder are read as Ledgeline reads them, but never written
    /// automatically). A path that does not exist yet is judged by the
    /// folders above it. The snapshot writer asks this before every
    /// write.
    ///
    /// # Errors
    /// [`WriteRefused::Outside`] for a path outside the root,
    /// [`WriteRefused::LinkedOut`] for one a link leads out of it,
    /// [`WriteRefused::Unresolved`] when the vault can't say where it leads.
    pub fn may_write(&self, path: &VaultPath) -> Result<(), WriteRefused> {
        if path.is_outside() {
            return Err(WriteRefused::Outside(path.to_string()));
        }
        match leads_out(self.vault(), path) {
            Ok(false) => Ok(()),
            Ok(true) => Err(WriteRefused::LinkedOut(path.to_string())),
            Err(error) => Err(WriteRefused::Unresolved {
                path: path.to_string(),
                message: std::io::Error::from(error.kind()).to_string(),
            }),
        }
    }

    /// The text of the template a `Template` display in the report at
    /// `report` names with `file=`: resolved as `@x.args` is
    /// ([`TemplatePath::resolve`]), read through the vault (never through a
    /// link out of the root, nor when it is a link itself), UTF-8, at most
    /// [`MAX_TEMPLATE_BYTES`].
    ///
    /// # Errors
    /// [`TemplateError::BadPath`] or [`TemplateError::Read`].
    pub fn template_source(&self, report: &VaultPath, file: &str) -> Result<String, TemplateError> {
        let report_dir = report.parent().unwrap_or_default().to_string();
        let path = TemplatePath::resolve(file, &report_dir)?;
        let read = |message: String| TemplateError::Read {
            path: path.as_str().to_string(),
            message,
        };
        let vault_path = VaultPath::new(path.as_str()).map_err(|e| read(e.to_string()))?;
        refuse_linked_out(self.vault(), &vault_path)
            .and_then(|()| self.read_text(&vault_path, MAX_TEMPLATE_BYTES))
            .map_err(read)
    }

    /// Every template the `Template` displays of `body` name with `file=`,
    /// read as [`Self::template_source`] reads them, keyed by the `file=`
    /// text: what [`crate::RenderContext::templates`] holds. Each failure is
    /// kept as its message, so the display falls back to the table with a
    /// warning saying why. The app, `embed` and `render` all load them so.
    #[must_use]
    pub fn block_templates(
        &self,
        report: &VaultPath,
        body: &BlockBody,
    ) -> BTreeMap<String, Result<String, String>> {
        body.displays
            .iter()
            .filter(|d| d.kind.is_some_and(|k| k.id == KindId::Template))
            .filter_map(|d| d.option("file"))
            .map(|file| {
                (
                    file.to_string(),
                    self.template_source(report, file)
                        .map_err(|e| e.to_string()),
                )
            })
            .collect()
    }

    /// `[reporter] snapshot-images` from a hand-made `ledgeline.toml` at the
    /// root: only read, never written. `None` when there is
    /// no file, no key, or a value other than `inline` or `files` (the
    /// caller falls back to `inline`).
    #[must_use]
    pub fn snapshot_images_setting(&self) -> Option<SnapshotImages> {
        let path = VaultPath::root().child(LEDGER_FILE).ok()?;
        match ledger_file::read(self.vault(), &path) {
            LedgerFile::Present { document, .. } => {
                match document.get("reporter")?.get("snapshot-images")?.as_str()? {
                    "inline" => Some(SnapshotImages::Inline),
                    "files" => Some(SnapshotImages::Files),
                    _ => None,
                }
            }
            LedgerFile::Missing | LedgerFile::Unusable(_) => None,
        }
    }

    /// `[reporter] journals` from a hand-made `ledgeline.toml` at the root
    /// (a hand-set `[reporter] journals` can narrow what the
    /// Track and Metrics area reads). Only read, never written.
    ///
    /// `None` when there is no file or no such key. Otherwise the entries
    /// that name a journal inside the folder (root-relative, or with a
    /// leading `/`, judged as `[reporter] journal` is), in order, without
    /// repeats, and a warning for each entry that doesn't: missing, not a
    /// journal, outside the folder or through a link out of it (Track
    /// writes entries into these files, so it keeps to the folder's own).
    /// A value that isn't a path or a list of paths is one warning and no
    /// journals; the caller falls back to its usual journals then.
    #[must_use]
    pub fn track_journals_setting(&self) -> Option<TrackJournals> {
        let path = VaultPath::root().child(LEDGER_FILE).ok()?;
        let LedgerFile::Present { document, .. } = ledger_file::read(self.vault(), &path) else {
            return None;
        };
        let item = document.get("reporter")?.get(TRACK_JOURNALS)?;
        let mut out = TrackJournals::default();
        let entries: Vec<String> = if let Some(one) = item.as_str() {
            vec![one.to_string()]
        } else if let Some(list) = item.as_array().and_then(|list| {
            list.iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect()
        }) {
            list
        } else {
            out.warnings.push(format!(
                "`[reporter] {TRACK_JOURNALS}` in ledgeline.toml should be a path or a list of paths; \
                 it is ignored"
            ));
            return Some(out);
        };
        for entry in entries {
            let shown = entry.escape_debug().to_string();
            let warn = |why: &str| {
                format!(
                    "`[reporter] {TRACK_JOURNALS}` in ledgeline.toml: {shown} {why}, so Track leaves it out"
                )
            };
            match self.resolve_entry(&VaultPath::root(), &entry) {
                Ok(journal) if journal.is_outside() || self.may_write(&journal).is_err() => {
                    out.warnings.push(warn(
                        "is outside the folder (Track reads only the folder's own journals)",
                    ));
                }
                Ok(journal) => {
                    if !out.journals.contains(&journal) {
                        out.journals.push(journal);
                    }
                }
                Err((why, _)) => out.warnings.push(warn(&format!("can't be read ({why})"))),
            }
        }
        Some(out)
    }

    /// `[reporter] journal` from a hand-made `ledgeline.toml` at the root:
    /// `None` when there is no file or no such key.
    fn settings_journals(&self) -> Result<Option<Vec<String>>, InputsError> {
        let path = VaultPath::root()
            .child(LEDGER_FILE)
            .map_err(|e| InputsError::Settings(e.to_string()))?;
        match ledger_file::read(self.vault(), &path) {
            LedgerFile::Missing => Ok(None),
            LedgerFile::Unusable(why) => Err(InputsError::Settings(why.to_string())),
            LedgerFile::Present { document, .. } => {
                let Some(item) = document.get("reporter").and_then(|t| t.get("journal")) else {
                    return Ok(None);
                };
                if let Some(one) = item.as_str() {
                    return Ok(Some(vec![one.to_string()]));
                }
                item.as_array()
                    .and_then(|list| {
                        list.iter()
                            .map(|v| v.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                    })
                    .filter(|list| !list.is_empty())
                    .map(Some)
                    .ok_or_else(|| {
                        InputsError::Settings(
                            "`[reporter] journal` should be a path or a list of paths".to_string(),
                        )
                    })
            }
        }
    }

    fn resolve_entries(
        &self,
        base: &VaultPath,
        entries: &[String],
    ) -> Result<Vec<VaultPath>, InputsError> {
        entries
            .iter()
            .map(|entry| {
                self.resolve_entry(base, entry)
                    .map_err(|(why, refusal)| InputsError::BadEntry {
                        entry: entry.escape_debug().to_string(),
                        why,
                        refusal,
                    })
            })
            .collect()
    }

    /// One journal entry, judged as an `include` written in `base` (or, with
    /// a leading `/`, at the root) would be — Ledgeline's guards, the same
    /// vault — then required to have a journal extension and to be a regular
    /// file, through a link out too.
    fn resolve_entry(
        &self,
        base: &VaultPath,
        raw: &str,
    ) -> Result<VaultPath, (String, Option<IncludeRefusal>)> {
        let plain = |why: String| (why, None);
        if raw.trim().is_empty() {
            return Err(plain("it is empty".to_string()));
        }
        if has_control(raw) {
            return Err(plain("it contains a control character".to_string()));
        }
        // Judged on the whole entry, before `/` is read as the root: `//x` is
        // a network path, never `/x` from the root.
        if network_or_device(raw) {
            return Err(refused(IncludeRefusal::Network));
        }
        let (base, written) = match raw.strip_prefix('/') {
            Some(rest) => (VaultPath::root(), rest),
            None => (base.clone(), raw),
        };
        if !written
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(is_journal_name)
        {
            return Err(plain(format!(
                "a journal must end in one of .{}",
                JOURNAL_EXTENSIONS.join(", .")
            )));
        }
        let path = admit_named_journal(self.vault(), &base, written).map_err(|error| {
            match (error.include_refusal(), error) {
                (Some(refusal), _) => refused(refusal),
                (None, ParseError::Include(why)) => plain(why),
                (None, other) => plain(other.to_string()),
            }
        })?;
        let not_found = || plain(format!("{path} was not found"));
        let not_regular = || plain(format!("{path} is not a regular file"));
        // A link out (or a path out) was followed while it was admitted; what
        // it leads to is described by following it again.
        let entry = match self.vault().follow_link_out(&path) {
            Ok(Some(LinkedOut { entry, .. })) => entry,
            _ => self.vault().stat(&path).ok().flatten(),
        };
        match entry {
            Some(entry) if entry.is_file() => Ok(path),
            Some(_) => Err(not_regular()),
            None => Err(not_found()),
        }
    }

    /// A file as UTF-8, capped, never through a symlink.
    fn read_text(&self, path: &VaultPath, cap: u64) -> Result<String, String> {
        let (bytes, _) = self
            .vault()
            .read_pinned(path, Some(cap))
            .map_err(|error| read_failure(&error, cap))?;
        String::from_utf8(bytes).map_err(|_| "it is not UTF-8 text".to_string())
    }
}

/// Whether `path`, or a folder on its way, is a link that leads out of the
/// root (or into a place no vault follows one).
///
/// Resolving, not following: `canonicalize` answers `OutsideRoot` for a link
/// out even on a vault that follows links out, and asking it marks nothing
/// as followed.
fn leads_out(vault: &dyn Vault, path: &VaultPath) -> Result<bool, VaultError> {
    match canonicalize_existing_prefix(vault, path) {
        Ok(resolved) => Ok(resolved.is_outside()),
        Err(
            VaultError::OutsideRoot { .. }
            | VaultError::HiddenTarget { .. }
            | VaultError::SystemTarget { .. }
            | VaultError::NetworkTarget { .. },
        ) => Ok(true),
        Err(error) => Err(error),
    }
}

/// Args files and templates must be inside the root. A read refuses a link
/// only as the last name of a path, so a linked folder on the way is refused
/// here.
fn refuse_linked_out(vault: &dyn Vault, path: &VaultPath) -> Result<(), String> {
    match leads_out(vault, path) {
        Ok(false) => Ok(()),
        Ok(true) => Err("it leads out of the report folder through a link".to_string()),
        Err(error) => Err(std::io::Error::from(error.kind()).to_string()),
    }
}

/// Each journal parsed as it is on disk now.
fn parse_all(
    vault: &dyn Vault,
    journals: &[VaultPath],
    redactor: &Redactor,
) -> Result<Vec<ParsedJournal>, InputsError> {
    journals
        .iter()
        .map(|journal| {
            parse_journal_in(vault, journal, &HashMap::new()).map_err(|error| {
                InputsError::Refused {
                    journal: journal.to_string(),
                    message: redactor.apply(&error.to_string()),
                    refusal: error.include_refusal(),
                }
            })
        })
        .collect()
}

/// Every file `parsed` read, with its fingerprint: [`Inputs::sources`].
fn stamps(parsed: &[ParsedJournal]) -> Vec<SourceStamp> {
    parsed
        .iter()
        .flat_map(|parsed| {
            let journals = parsed.sources.iter().map(|source| {
                let revision = source.read.as_ref().map(|(_, revision)| revision);
                (&source.path, revision)
            });
            journals.chain(parsed.data.iter().map(|d| (&d.path, d.revision.as_ref())))
        })
        .map(|(path, revision)| SourceStamp {
            revision: revision
                .map(|revision| revision.token())
                .unwrap_or_default(),
            path: path.clone(),
        })
        .collect()
}

/// The pre-flight's refusal of a journal including something the native
/// parse did not read ([`ledgeline_core::Journal::unsafe_for_hledger`]). The
/// native parse is the gate, so hledger must never convert data or read a
/// rules file the parse did not: a rules file's `source | COMMAND` runs a
/// shell command, and the parse refuses every one it finds. A finding keeps
/// the text of a file outside the folder out of its message.
fn unread_data(
    journals: &[VaultPath],
    parsed: &[ParsedJournal],
    redactor: &Redactor,
) -> Option<InputsError> {
    journals.iter().zip(parsed).find_map(|(journal, parsed)| {
        let unread = parsed.journal.unsafe_for_hledger()?;
        Some(InputsError::Refused {
            journal: journal.to_string(),
            message: redactor.apply(&format!(
                "{}:{}: {}.",
                unread.source_file.display(),
                unread.line,
                unread.message
            )),
            refusal: None,
        })
    })
}

/// A guard's refusal of a journal entry.
fn refused(refusal: IncludeRefusal) -> (String, Option<IncludeRefusal>) {
    (refusal_reason(refusal).to_string(), Some(refusal))
}

fn read_failure(error: &VaultError, cap: u64) -> String {
    match error {
        VaultError::NotFound { .. } => "not found".to_string(),
        error if error.kind() == std::io::ErrorKind::FileTooLarge => {
            format!("it is larger than {} KiB", cap / 1024)
        }
        error if error.is_not_regular_file() => {
            "it is not a regular file (a symbolic link is never followed)".to_string()
        }
        _ => std::io::Error::from(error.kind()).to_string(),
    }
}

/// `@path.args` files read from a [`ReportRoot`]'s vault: capped, UTF-8,
/// never through a symlink.
#[derive(Debug)]
pub struct VaultArgs<'a> {
    vault: &'a dyn Vault,
    report_dir: String,
}

impl ArgsResolver for VaultArgs<'_> {
    fn report_dir(&self) -> &str {
        &self.report_dir
    }

    fn read_args(&self, path: &ArgsPath) -> Result<String, String> {
        let path = VaultPath::new(path.as_str()).map_err(|e| e.to_string())?;
        refuse_linked_out(self.vault, &path)?;
        let (bytes, _) = self
            .vault
            .read_pinned(&path, Some(MAX_ARGS_BYTES))
            .map_err(|error| read_failure(&error, MAX_ARGS_BYTES))?;
        String::from_utf8(bytes).map_err(|_| "it is not UTF-8 text".to_string())
    }
}

mod find;
#[cfg(test)]
mod tests;

pub use find::find_root;
